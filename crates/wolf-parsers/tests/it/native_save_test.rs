//! Native Game.exe `.sav` container: the 3-pass cipher, the v2
//! checksum, the header record, and the v3 checksum.
//!
//! The authentic fixture is `.targets/owner_saves/v200/System.sav` (not
//! checked in); that test is skipped when it is absent.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::save_cipher::{
    MsvcLcg, NATIVE_HEADER_LEN, NativeSaveCipher, SaveCipherError, SaveHeaderRecord,
};

fn system_sav() -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/owner_saves/v200/System.sav");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!("skipped: {} not found", path.display());
            None
        }
    }
}

/// A plaintext payload: delimiter, a two-byte title length, the title, the
/// version magic, then filler.
fn synthetic_payload() -> Vec<u8> {
    let mut payload = vec![0x19, 0x05, 0x00];
    payload.extend_from_slice(b"Test\0");
    payload.extend_from_slice(&0x007Du16.to_le_bytes());
    payload.extend((0..=255u8).cycle().take(1000));
    payload
}

#[test]
fn lcg_follows_the_msvc_crt() {
    // srand(1) then rand() is 41, 18467, 6334 on the MSVC CRT.
    let mut lcg = MsvcLcg::new(1);
    assert_eq!(lcg.rand(), 41);
    assert_eq!(lcg.rand(), 18467);
    assert_eq!(lcg.rand(), 6334);
    // The fourth value is 26500; mask() is (26500 & 0xFF000) >> 12 = 6.
    assert_eq!(lcg.mask(), 6);
}

#[test]
fn authentic_system_sav_decrypts() {
    let Some(file) = system_sav() else {
        return;
    };
    assert_eq!(file.len(), 44_080);
    let payload = NativeSaveCipher::decrypt_v2(&file).expect("authentic save decrypts");
    // The checksum covers the runtime salt in Record 3, so it differs per
    // file.
    let sum = payload.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    assert_eq!(file[2], sum, "header checksum");
    assert_eq!(payload.len(), file.len() - NATIVE_HEADER_LEN);
    assert_eq!(payload[0], 0x19);
    let (record, used) = SaveHeaderRecord::parse(&payload).expect("header record");
    assert_eq!(
        record.title_raw.last(),
        Some(&0),
        "the title is NUL-terminated"
    );
    assert_eq!(record.title().len() + 1, record.title_raw.len());
    assert_eq!(record.version_magic, 0x007D);
    assert_eq!(used, 1 + 2 + record.title_raw.len() + 2);
}

#[test]
fn authentic_system_sav_reencrypts_to_the_same_payload() {
    let Some(file) = system_sav() else {
        return;
    };
    let payload = NativeSaveCipher::decrypt_v2(&file).unwrap();
    let keys = [file[0], file[3], file[9]];
    let again = NativeSaveCipher::encrypt_v2(&payload, keys);
    assert_eq!(again[NATIVE_HEADER_LEN..], file[NATIVE_HEADER_LEN..]);
    assert_eq!(again[2], file[2]);
    assert_eq!(NativeSaveCipher::decrypt_v2(&again).unwrap(), payload);
}

#[test]
fn encrypt_then_decrypt_restores_the_payload() {
    let payload = synthetic_payload();
    let file = NativeSaveCipher::encrypt_v2(&payload, [0x12, 0xAB, 0xFF]);
    assert_eq!(file.len(), NATIVE_HEADER_LEN + payload.len());
    assert_eq!([file[0], file[3], file[9]], [0x12, 0xAB, 0xFF]);
    assert_eq!((file[6], file[8]), (0, 0), "v2 flag and mode");
    let sum = payload.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    assert_eq!(file[2], sum);
    assert_ne!(file[NATIVE_HEADER_LEN..], payload[..], "encrypted");
    assert_eq!(NativeSaveCipher::decrypt_v2(&file).unwrap(), payload);
}

#[test]
fn a_flipped_payload_bit_fails_the_checksum() {
    let mut file = NativeSaveCipher::encrypt_v2(&synthetic_payload(), [7, 8, 9]);
    file[NATIVE_HEADER_LEN + 500] ^= 0x04;
    assert!(matches!(
        NativeSaveCipher::decrypt_v2(&file),
        Err(SaveCipherError::InvalidChecksum { .. })
    ));
}

#[test]
fn short_files_a_bad_delimiter_and_v3_files_are_rejected() {
    assert_eq!(
        NativeSaveCipher::decrypt_v2(&[0; 19]),
        Err(SaveCipherError::TooShort { len: 19 })
    );
    let mut payload = synthetic_payload();
    payload[0] = 0x18;
    let file = NativeSaveCipher::encrypt_v2(&payload, [1, 2, 3]);
    assert_eq!(
        NativeSaveCipher::decrypt_v2(&file),
        Err(SaveCipherError::InvalidDelimiter { found: Some(0x18) })
    );
    let empty = NativeSaveCipher::encrypt_v2(&[], [1, 2, 3]);
    assert_eq!(
        NativeSaveCipher::decrypt_v2(&empty),
        Err(SaveCipherError::InvalidDelimiter { found: None })
    );
    // A v3 container (flag 0x55, compressed mode) is not a v2 save.
    let mut v3 = NativeSaveCipher::encrypt_v2(&synthetic_payload(), [1, 2, 3]);
    v3[6] = 0x55;
    v3[8] = 1;
    assert_eq!(
        NativeSaveCipher::decrypt_v2(&v3),
        Err(SaveCipherError::UnsupportedFormat {
            flag: 0x55,
            mode: 1
        })
    );
}

#[test]
fn header_record_rejects_truncation() {
    assert_eq!(
        SaveHeaderRecord::parse(&[0x19, 0x0B, 0x00, b'M']),
        Err(SaveCipherError::Truncated)
    );
    assert_eq!(
        SaveHeaderRecord::parse(&[]),
        Err(SaveCipherError::Truncated)
    );
}

/// Recomputes the §4.2 checksum by hand for each `salt % 3` mode and stores
/// it in a header: high byte at 4, low byte at 7, salt at 9.
fn v3_header(salt: u8, chk: u16) -> [u8; NATIVE_HEADER_LEN] {
    let mut header = [0u8; NATIVE_HEADER_LEN];
    let [high, low] = chk.to_be_bytes();
    header[4] = high;
    header[7] = low;
    header[9] = salt;
    header
}

#[test]
fn v3_checksum_follows_the_salt_mode() {
    let payload = [0x19u8, 0x01, 0x02, 0xF0];
    let si = 0x19u16 ^ 0x01 ^ 0x02 ^ 0xF0;
    // salt 6: mode 0, 7 * (salt ^ si) + 0x11.
    let m0 = 7 * (6 ^ si) + 0x11;
    assert!(NativeSaveCipher::verify_v3_checksum(
        &v3_header(6, m0),
        &payload
    ));
    // salt 0x1C: mode 1, a 16-bit nibble rotate: 0x1C >> 4 | 0x1C << 4 = 0x1C1.
    let m1 = (0x1C1 ^ si ^ 0x55) + 0x1C;
    assert!(NativeSaveCipher::verify_v3_checksum(
        &v3_header(0x1C, m1),
        &payload
    ));
    // salt 5: mode 2.
    let m2 = ((!5u16 ^ si).wrapping_add(0x33).wrapping_mul(3)) ^ 5;
    assert!(NativeSaveCipher::verify_v3_checksum(
        &v3_header(5, m2),
        &payload
    ));
    assert!(!NativeSaveCipher::verify_v3_checksum(
        &v3_header(5, m2 ^ 1),
        &payload
    ));
}

#[test]
fn v3_checksum_mode_one_keeps_the_high_nibble_of_the_rotate() {
    // salt 0x4F: mode 1, rotate 0x4F4, so the high byte of the checksum
    // is 0x04 for an empty payload: (0x4F4 ^ 0 ^ 0x55) + 0x4F = 0x4F0.
    assert_eq!(NativeSaveCipher::v3_checksum(0x4F, &[]), 0x04F0);
}

#[test]
fn authentic_v3_save_passes_its_checksum() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/wolf_game/goldens/runs/run3/Save/SaveData01.sav");
    let Ok(file) = std::fs::read(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return;
    };
    // The salt and the stored checksum are the file's own (they change with every run's save).
    let salt = file[9];
    let stored = u16::from_be_bytes([file[4], file[7]]);
    let payload = NativeSaveCipher::decrypt_v3(&file).unwrap();
    assert_eq!(NativeSaveCipher::v3_checksum(salt, &payload), stored);
}

const V3_BYTE11: u8 = 15;
const V3_BYTE14: u8 = 95;

/// A v3 container (flag 0x55, mode 3) holding `payload`.
fn synthetic_v3(payload: &[u8], keys: [u8; 3], salt: u8) -> Vec<u8> {
    NativeSaveCipher::encrypt_v3(payload, keys, salt, V3_BYTE11, V3_BYTE14)
}

#[test]
fn decrypt_v3_restores_the_compressed_payload() {
    let payload = synthetic_payload();
    for salt in [6, 0x1C, 5] {
        let file = synthetic_v3(&payload, [0x12, 0xAB, 0xFF], salt);
        assert_eq!(
            NativeSaveCipher::decrypt_v3(&file).unwrap(),
            payload,
            "salt {salt}"
        );
    }
}

#[test]
fn decrypt_v3_rejects_what_is_not_a_mode_3_container() {
    let file = synthetic_v3(&synthetic_payload(), [1, 2, 3], 6);
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&file[..19]),
        Err(SaveCipherError::TooShort { len: 19 })
    );
    let mut v2 = file.clone();
    v2[6] = 0;
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&v2),
        Err(SaveCipherError::UnsupportedFormat { flag: 0, mode: 3 })
    );
    let mut other_mode = file;
    other_mode[8] = 0xFF;
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&other_mode),
        Err(SaveCipherError::UnsupportedFormat {
            flag: 0x55,
            mode: 0xFF
        })
    );
}

#[test]
fn decrypt_v3_checks_the_checksum_the_delimiter_and_the_sizes() {
    let payload = synthetic_payload();
    let mut file = synthetic_v3(&payload, [4, 5, 6], 6);
    file[7] ^= 1;
    assert!(matches!(
        NativeSaveCipher::decrypt_v3(&file),
        Err(SaveCipherError::InvalidV3Checksum { .. })
    ));

    let mut bad_delimiter = payload.clone();
    bad_delimiter[0] = 0x18;
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&synthetic_v3(&bad_delimiter, [4, 5, 6], 6)),
        Err(SaveCipherError::InvalidDelimiter { found: Some(0x18) })
    );

    // A compressed size past the end of the file, and a decompressed size
    // that no LZ4 block of that length could expand to.
    let mut cut = synthetic_v3(&payload, [4, 5, 6], 6);
    cut.truncate(NATIVE_HEADER_LEN + 12);
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&cut),
        Err(SaveCipherError::Truncated)
    );
    let mut envelope = u32::MAX.to_le_bytes().to_vec();
    envelope.extend_from_slice(&4u32.to_le_bytes());
    envelope.extend_from_slice(&[0; 4]);
    let header = synthetic_v3(&payload, [4, 5, 6], 6);
    let huge =
        NativeSaveCipher::seal_v3(header[..NATIVE_HEADER_LEN].try_into().unwrap(), &envelope);
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&huge),
        Err(SaveCipherError::Decompression)
    );

    // Bytes left after the stated compressed block.
    let mut padded = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
    let block = lz4_flex::block::compress(&payload);
    padded.extend_from_slice(&u32::try_from(block.len()).unwrap().to_le_bytes());
    padded.extend_from_slice(&block);
    padded.extend_from_slice(&[0; 3]);
    let trailing =
        NativeSaveCipher::seal_v3(header[..NATIVE_HEADER_LEN].try_into().unwrap(), &padded);
    assert_eq!(
        NativeSaveCipher::decrypt_v3(&trailing),
        Err(SaveCipherError::TrailingData { extra: 3 })
    );
}

/// The owner's WOLF RPG Editor 3.733 saves (layout 0xA0), made by hand in a
/// copy of the vendored game (`.targets/owner_saves/README.txt`). Not
/// `wolf_game/Save`: the vendored Game.exe runs there and rewrites it.
fn wolf_game_save(name: &str) -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/owner_saves/v3/saveA")
        .join(name);
    let bytes = std::fs::read(&path).ok();
    if bytes.is_none() {
        eprintln!("skipped: {} not found", path.display());
    }
    bytes
}

/// The authentic Woditor v3.733 saves: both open, carry the
/// version magic 0x00A0, and re-encrypt to a container that opens to the
/// same payload.
#[test]
fn authentic_v3_saves_decrypt() {
    for (name, checksum) in [("System.sav", 0xFD8Eu16), ("SaveData01.sav", 0x06B6)] {
        let Some(file) = wolf_game_save(name) else {
            continue;
        };
        assert_eq!(u16::from(file[4]) << 8 | u16::from(file[7]), checksum);
        let payload = NativeSaveCipher::decrypt_v3(&file).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (record, _) = SaveHeaderRecord::parse(&payload).expect("header record");
        assert_eq!(record.version_magic, 0x00A0, "{name}");

        let again = NativeSaveCipher::encrypt_v3(
            &payload,
            [file[0], file[1], file[5]],
            file[9],
            file[11],
            file[14],
        );
        assert_eq!(
            NativeSaveCipher::decrypt_v3(&again).unwrap(),
            payload,
            "{name}"
        );
    }
}

#[test]
fn encrypt_v3_writes_the_header_fields_and_roundtrips() {
    let payload = synthetic_payload();
    let file = NativeSaveCipher::encrypt_v3(&payload, [0x12, 0xAB, 0xFF], 7, 200, 39);
    assert_eq!([file[0], file[1], file[5]], [0x12, 0xAB, 0xFF]);
    assert_eq!((file[6], file[8], file[9]), (0x55, 0x03, 7));
    assert_eq!((file[11], file[14]), (200, 39));
    let [high, low] = NativeSaveCipher::v3_checksum(7, &payload).to_be_bytes();
    assert_eq!((file[4], file[7]), (high, low));
    assert_eq!(NativeSaveCipher::decrypt_v3(&file).unwrap(), payload);
}

#[test]
fn the_permutation_offsets_follow_header_bytes_11_and_14() {
    let payload = synthetic_payload();
    // Every offset pair, including the extremes (29, 39) whose spans end at 139.
    for (b11, b14) in [(0, 0), (29, 39), (30, 40), (255, 255)] {
        let file = NativeSaveCipher::encrypt_v3(&payload, [1, 2, 3], 6, b11, b14);
        assert_eq!(NativeSaveCipher::decrypt_v3(&file).unwrap(), payload);
    }
}

#[test]
fn a_flipped_v3_body_bit_is_rejected() {
    let mut file = synthetic_v3(&synthetic_payload(), [9, 8, 7], 6);
    let last = file.len() - 1;
    file[last] ^= 0x10;
    assert!(NativeSaveCipher::decrypt_v3(&file).is_err());
}
