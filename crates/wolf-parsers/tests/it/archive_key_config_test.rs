//! `ArchiveKeyConfig`: the text format, the additive merge, the platform
//! default, and archives opened with a configuration. Everything is built
//! from placeholder bytes (`0x00 0x01 ...`, `0xAA`, `0x11`); the archives are
//! synthetic `DXArchive` v3 files framed with a placeholder password.

use pretty_assertions::assert_eq;
use wolf_parsers::{
    ArchiveKeyConfig, KeyConfigError, WolfArchive, WolfArchiveError, probe_archive_version_label,
    probe_archive_version_label_with_config,
};

/// A placeholder archive password; no runtime default.
pub(crate) const PLACEHOLDER: [u8; 6] = [0x11, 0x12, 0x13, 0x14, 0x15, 0x16];
const PLACEHOLDER_HEX: &str = "11 12 13 14 15 16";

/// The 12-byte stream key of a `DXArchive` v3 made from `password`.
fn stream_key(password: &[u8]) -> [u8; 12] {
    let mut k = [0xAA; 12];
    for (byte, &p) in k.iter_mut().zip(password.iter().cycle()) {
        *byte = p;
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

fn le32(value: usize) -> [u8; 4] {
    u32::try_from(value).expect("small").to_le_bytes()
}

/// A `DXArchive` v3 with `files` in its root directory, framed with the
/// stream key of `password`.
pub(crate) fn v3_archive(password: &[u8], files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut payloads = Vec::new();
    let mut names = Vec::new();
    let mut placed = Vec::new();
    for (name, data) in files {
        placed.push((names.len(), payloads.len(), data.len()));
        payloads.extend_from_slice(data);
        // An empty upper-case copy, then the name.
        names.extend_from_slice(&[0; 4]);
        names.extend_from_slice(name.as_bytes());
        names.push(0);
    }
    let data_start = 24;
    let name_table_at = data_start + payloads.len();
    let file_table_at = names.len();
    let dir_table_at = file_table_at + 44 * files.len();

    let mut head = names;
    for (name_at, offset, len) in placed {
        let mut record = [0u8; 44];
        record[0..4].copy_from_slice(&le32(name_at));
        record[32..36].copy_from_slice(&le32(offset));
        record[36..40].copy_from_slice(&le32(len));
        record[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        head.extend_from_slice(&record);
    }
    let mut directory = [0u8; 16];
    directory[8..12].copy_from_slice(&le32(files.len()));
    head.extend_from_slice(&directory);

    let mut bytes = b"DX\x03\x00".to_vec();
    for field in [
        head.len(),
        data_start,
        name_table_at,
        file_table_at,
        dir_table_at,
    ] {
        bytes.extend_from_slice(&le32(field));
    }
    bytes.extend_from_slice(&payloads);
    bytes.extend_from_slice(&head);
    let key = stream_key(password);
    for (byte, k) in bytes.iter_mut().zip(key.iter().cycle()) {
        *byte ^= k;
    }
    bytes
}

fn placeholder_config() -> ArchiveKeyConfig {
    ArchiveKeyConfig::from_str(&format!("v3_v6_candidates = [\"{PLACEHOLDER_HEX}\"]"))
        .expect("a placeholder keys file")
}

fn sample() -> Vec<u8> {
    v3_archive(
        &PLACEHOLDER,
        &[
            ("Data/a.txt", b"hello"),
            ("Data/b.bin", &[0x00, 0x01, 0x02]),
        ],
    )
}

// ---- the text format ------------------------------------------------------

#[test]
fn every_field_reads_in_every_notation() {
    let key = "11".repeat(32);
    let nonce = "22".repeat(12);
    let block = "AA".repeat(53);
    let text = format!(
        "# placeholder bytes only\n\
         v3_v6_candidates = [\"00 01 02\", \"0x03:04:05\"]   # two passwords\n\
         v8_331_keys = [\"{block}\"]\n\
         v8_350_salts = [\"00:01:02\", \"0x030405\"]\n\
         \n\
         [v8_legacy_seeds]\n\
         v2 = [\"0x00 0x01\"]\n\
         v300 = [\n    \"02 03\",\n    \"04 05\",\n]\n\
         v314 = \"06\"\n\
         chacha = [{{ key = \"{key}\", nonce = \"{nonce}\" }}]\n"
    );
    let config: ArchiveKeyConfig = text.parse().expect("parses");
    assert_eq!(config.v3_v6_candidates, [vec![0, 1, 2], vec![3, 4, 5]]);
    assert_eq!(config.v8_331_keys, [[0xAA; 53]]);
    assert_eq!(config.v8_350_salts, [[0, 1, 2], [3, 4, 5]]);
    assert_eq!(config.v8_legacy_seeds.v2, [vec![0, 1]]);
    assert_eq!(config.v8_legacy_seeds.v300, [vec![2, 3], vec![4, 5]]);
    assert_eq!(config.v8_legacy_seeds.v314, [vec![6]]);
    assert_eq!(config.v8_legacy_seeds.chacha, [([0x11; 32], [0x22; 12])]);
    assert_eq!(ArchiveKeyConfig::from_str(&text), Ok(config));
}

#[test]
fn dotted_names_and_sections_are_the_same_entries() {
    let dotted = ArchiveKeyConfig::from_str("v8_legacy_seeds.v300 = \"0A 0B\"").unwrap();
    let sectioned = ArchiveKeyConfig::from_str("[v8_legacy_seeds]\nv300 = \"0A 0B\"").unwrap();
    assert_eq!(dotted, sectioned);
    assert_eq!(dotted.v8_legacy_seeds.v300, [vec![0x0A, 0x0B]]);
}

#[test]
fn a_file_without_entries_is_the_empty_configuration() {
    for text in ["", "\n\n", "# only a comment\n", "[v8_legacy_seeds]\n"] {
        assert_eq!(
            ArchiveKeyConfig::from_str(text),
            Ok(ArchiveKeyConfig::empty())
        );
    }
}

#[test]
fn a_bad_file_names_the_line_and_never_the_bytes() {
    let written = "5A5B5C5D5E5F";
    let cases: [(String, KeyConfigError); 6] = [
        (
            format!("\nv3_v6_candidates = [\"{written}\", \"5Z\"]"),
            KeyConfigError::InvalidHex {
                line: 2,
                field: "v3_v6_candidates",
            },
        ),
        (
            format!("v8_331_keys = \"{written}\""),
            KeyConfigError::WrongLength {
                line: 1,
                field: "v8_331_keys",
                expected: 53,
                found: 6,
            },
        ),
        (
            format!("v8_350_salts = \"{written}\""),
            KeyConfigError::WrongLength {
                line: 1,
                field: "v8_350_salts",
                expected: 3,
                found: 6,
            },
        ),
        (
            format!("# one\n# two\nunknown_name = \"{written}\""),
            KeyConfigError::UnknownKey { line: 3 },
        ),
        (
            format!("v3_v6_candidates = \"{written}"),
            KeyConfigError::Syntax {
                line: 1,
                expected: "a closing quote",
            },
        ),
        (
            "v3_v6_candidates = \" \"".to_owned(),
            KeyConfigError::Empty {
                line: 1,
                field: "v3_v6_candidates",
            },
        ),
    ];
    for (text, expected) in cases {
        let error = ArchiveKeyConfig::from_str(&text).expect_err(&text);
        assert_eq!(error, expected, "{text}");
        for shown in [error.to_string(), format!("{error:?}")] {
            assert!(!shown.to_ascii_uppercase().contains("5A5B"), "{shown}");
            assert!(!shown.contains(written), "{shown}");
        }
    }
}

// ---- empty, merge, platform default --------------------------------------

#[test]
fn the_empty_configuration_holds_no_candidate() {
    let empty = ArchiveKeyConfig::empty();
    assert!(empty.is_empty());
    assert_eq!(empty, ArchiveKeyConfig::default());
    assert!(empty.v3_v6_candidates.is_empty());
    assert!(empty.v8_331_keys.is_empty());
    assert!(empty.v8_350_salts.is_empty());
    assert!(empty.v8_legacy_seeds.is_empty());
}

#[test]
fn a_merge_appends_unique_entries_and_never_removes_one() {
    let mut base = ArchiveKeyConfig::platform_default();
    let before = base.clone();
    let overlay = ArchiveKeyConfig::from_str(
        "v3_v6_candidates = [\"00 01 02\", \"00 01 02\"]\n\
         v8_350_salts = [\"00 01 02\"]\n\
         v8_legacy_seeds.v2 = [\"0x0001\"]",
    )
    .unwrap();
    base.merge(overlay.clone());
    // What was there is still there, in its place, and the new entries follow.
    assert_eq!(
        base.v3_v6_candidates.get(..before.v3_v6_candidates.len()),
        Some(&before.v3_v6_candidates[..])
    );
    assert_eq!(
        base.v3_v6_candidates.len(),
        before.v3_v6_candidates.len() + 1
    );
    assert_eq!(base.v3_v6_candidates.last(), Some(&vec![0, 1, 2]));
    assert_eq!(base.v8_350_salts.len(), before.v8_350_salts.len() + 1);
    assert_eq!(base.v8_331_keys, before.v8_331_keys);
    assert_eq!(base.v8_legacy_seeds.v2.last(), Some(&vec![0, 1]));
    // The same overlay again, and an empty one, change nothing.
    let merged = base.clone();
    base.merge(overlay);
    base.merge(ArchiveKeyConfig::empty());
    assert_eq!(base, merged);
}

#[test]
fn a_merge_into_the_empty_configuration_is_the_overlay() {
    let overlay = placeholder_config();
    let mut config = ArchiveKeyConfig::empty();
    config.merge(overlay.clone());
    assert_eq!(config, overlay);
}

#[test]
fn debug_prints_how_many_and_never_what() {
    let config = ArchiveKeyConfig::from_str(&format!(
        "v3_v6_candidates = [\"{PLACEHOLDER_HEX}\"]\nv8_331_keys = \"{}\"",
        "AB".repeat(53)
    ))
    .unwrap();
    let shown = format!("{config:?}");
    assert!(shown.contains("v3_v6_candidates: 1"), "{shown}");
    assert!(shown.contains("v8_331_keys: 1"), "{shown}");
    for byte in ["171", "0xAB", "0xab", "17", "18, 19"] {
        assert!(!shown.contains(byte), "{byte} in {shown}");
    }
}

#[cfg(feature = "default-framing")]
#[test]
fn the_platform_default_holds_the_standard_parameters() {
    let defaults = ArchiveKeyConfig::platform_default();
    assert_eq!(defaults, ArchiveKeyConfig::builtin_defaults());
    assert_eq!(defaults.v3_v6_candidates.len(), 3);
    assert_eq!(defaults.v8_331_keys.len(), 1);
    assert_eq!(defaults.v8_350_salts.len(), 1);
    assert_eq!(defaults.v8_legacy_seeds.v2.len(), 1);
    assert_eq!(defaults.v8_legacy_seeds.v300.len(), 1);
    assert_eq!(defaults.v8_legacy_seeds.v314.len(), 1);
    assert_eq!(defaults.v8_legacy_seeds.chacha.len(), 1);
    // Nine entries: the ten constants, the ChaCha key and nonce being one pair.
    assert_eq!(defaults.len(), 9);
}

#[cfg(not(feature = "default-framing"))]
#[test]
fn the_platform_default_is_empty_without_the_feature() {
    assert_eq!(
        ArchiveKeyConfig::platform_default(),
        ArchiveKeyConfig::empty()
    );
}

// ---- archives opened with a configuration ---------------------------------

#[test]
fn a_candidate_of_the_configuration_opens_the_archive() {
    let bytes = sample();
    let config = placeholder_config();
    let archive = WolfArchive::open_with_config(&bytes, None, &config).expect("opens");
    assert_eq!(
        archive.names().collect::<Vec<_>>(),
        ["Data/a.txt", "Data/b.bin"]
    );
    assert_eq!(archive.read(&bytes, "data/A.TXT").unwrap(), b"hello");
    assert_eq!(archive.read(&bytes, "Data/b.bin").unwrap(), [0, 1, 2]);

    let source: &[u8] = &bytes;
    let ranged = WolfArchive::open_source_with_config(&source, None, &config).expect("opens");
    assert_eq!(ranged.read_source(&source, "Data/a.txt").unwrap(), b"hello");
}

#[test]
fn without_the_candidate_the_archive_needs_a_key() {
    let bytes = sample();
    for config in [
        ArchiveKeyConfig::platform_default(),
        ArchiveKeyConfig::empty(),
    ] {
        assert!(matches!(
            WolfArchive::open_with_config(&bytes, None, &config),
            Err(WolfArchiveError::NeedsKey)
        ));
        assert!(matches!(
            WolfArchive::open_with_config(&bytes, Some(b"another"), &config),
            Err(WolfArchiveError::WrongKey)
        ));
    }
    assert!(matches!(
        WolfArchive::open(&bytes),
        Err(WolfArchiveError::NeedsKey)
    ));
    assert!(matches!(
        WolfArchive::open_with(&bytes, Some(b"another")),
        Err(WolfArchiveError::WrongKey)
    ));
}

#[test]
fn the_creators_own_passphrase_still_opens_it_without_any_default() {
    let bytes = sample();
    let empty = ArchiveKeyConfig::empty();
    assert!(WolfArchive::open_with_config(&bytes, Some(&PLACEHOLDER), &empty).is_ok());
    assert!(WolfArchive::open_with(&bytes, Some(&PLACEHOLDER)).is_ok());
}

#[test]
fn a_merged_overlay_adds_to_the_defaults() {
    let bytes = sample();
    let mut config = ArchiveKeyConfig::platform_default();
    config.merge(placeholder_config());
    assert!(WolfArchive::open_with_config(&bytes, None, &config).is_ok());
}

#[test]
fn the_label_probe_follows_the_configuration() {
    let bytes = sample();
    assert_eq!(
        probe_archive_version_label_with_config(&bytes, &placeholder_config()),
        Some("WOLF RPG v2.00")
    );
    assert_eq!(
        probe_archive_version_label_with_config(&bytes, &ArchiveKeyConfig::empty()),
        None
    );
    assert_eq!(probe_archive_version_label(&bytes), None);
}

#[cfg(feature = "default-framing")]
#[test]
fn a_v8_header_is_labelled_with_or_without_candidates() {
    // The label of a v8 archive is its header's crypt version alone.
    let mut header = [0u8; 64];
    header[..4].copy_from_slice(b"DX\x08\x00");
    header[46..48].copy_from_slice(&0x15Eu16.to_le_bytes());
    assert_eq!(probe_archive_version_label(&header), Some("WOLF RPG v3.50"));
    assert_eq!(
        probe_archive_version_label_with_config(&header, &ArchiveKeyConfig::empty()),
        Some("WOLF RPG v3.50")
    );
}

#[test]
fn a_v8_archive_without_a_candidate_is_protected() {
    // A v8 header of crypt version 0x14B over a body that no placeholder
    // framing opens: no candidate, or a placeholder candidate, is `Protected`.
    let mut bytes = vec![0u8; 256];
    bytes[..4].copy_from_slice(b"DX\x08\x00");
    bytes[46..48].copy_from_slice(&0x14Bu16.to_le_bytes());
    let mut with_block = ArchiveKeyConfig::empty();
    with_block.v8_331_keys.push([0x11; 53]);
    for config in [ArchiveKeyConfig::empty(), with_block] {
        assert!(matches!(
            WolfArchive::open_with_config(&bytes, None, &config),
            Err(WolfArchiveError::Protected)
        ));
    }
}

// ---- protected `.wolfx` entries -------------------------------------------

fn open_sample(files: &[(&str, &[u8])]) -> (Vec<u8>, Result<WolfArchive, WolfArchiveError>) {
    let bytes = v3_archive(&PLACEHOLDER, files);
    let opened = WolfArchive::open_with_config(&bytes, None, &placeholder_config());
    (bytes, opened)
}

#[test]
fn a_wolfx_entry_that_is_not_a_font_protects_the_archive() {
    for name in [
        "Data/Pic.png.wolfx",
        "Data/readme.wolfx",
        "DATA/PIC.PNG.WOLFX",
        "x.ttf.wolfx.png.wolfx",
    ] {
        let (_, opened) = open_sample(&[("Data/a.txt", b"ok"), (name, b"anything")]);
        assert!(
            matches!(opened, Err(WolfArchiveError::Protected)),
            "{name}: {opened:?}"
        );
    }
}

#[test]
fn a_wrapped_font_does_not_protect_the_archive() {
    let magic: &[u8] = b"WOLFX\x01\x02\x03";
    let (bytes, opened) = open_sample(&[
        ("Fonts/A.ttf.wolfx", magic),
        ("Fonts/b.OTF.WOLFX", magic),
        ("Fonts/c.ttc.wolfx", magic),
        ("Data/a.txt", b"ok"),
    ]);
    let archive = opened.expect("opens");
    assert_eq!(archive.names().count(), 4);
    // The archive layer lets a font be read; the host decides not to use it.
    assert_eq!(archive.read(&bytes, "Fonts/A.ttf.wolfx").unwrap(), magic);
    assert_eq!(archive.read(&bytes, "Data/a.txt").unwrap(), b"ok");
}

#[test]
fn a_payload_with_the_wolfx_magic_is_protected_unless_it_is_a_font() {
    let magic: &[u8] = b"WOLFX\x01\x02\x03";
    let (bytes, opened) = open_sample(&[
        ("Data/Map.dat", magic),
        ("Data/ok.dat", b"WOLF"),
        ("Fonts/plain.ttf", magic),
        ("Fonts/plain.OTC", magic),
    ]);
    let archive = opened.expect("opens: no entry is named like a protected file");
    assert!(matches!(
        archive.read(&bytes, "Data/Map.dat"),
        Err(WolfArchiveError::Protected)
    ));
    assert_eq!(archive.read(&bytes, "Data/ok.dat").unwrap(), b"WOLF");
    assert_eq!(archive.read(&bytes, "Fonts/plain.ttf").unwrap(), magic);
    // A name that is not a font name is not exempt.
    assert!(matches!(
        archive.read(&bytes, "Fonts/plain.OTC"),
        Err(WolfArchiveError::Protected)
    ));
}
