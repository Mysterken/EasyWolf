//! A v8 archive whose crypt version is one of the Pro edition's (`0x3E8` and up) is refused as
//! protected from its header alone, before any key is tried; a crypt version the reader does not
//! know below that bound stays "unsupported". The headers are synthetic.

use wolf_parsers::{ArchiveKeyConfig, WolfArchive, WolfArchiveError};

/// A 64-byte `DX` v8 header of crypt version `crypt_version`, nothing else.
fn v8_header(crypt_version: u32) -> Vec<u8> {
    let mut header = vec![0u8; 64];
    header[..4].copy_from_slice(b"DX\x08\x00");
    header[40..44].copy_from_slice(&932u32.to_le_bytes());
    header[44..48].copy_from_slice(&(crypt_version << 16).to_le_bytes());
    header[48] = 12;
    header
}

#[test]
fn pro_crypt_versions_are_refused_as_protected_without_a_key() {
    for crypt_version in [0x3E8, 0x3F2, 0x3FC, 0x7FFF] {
        let header = v8_header(crypt_version);
        // No candidate key at all: the refusal comes from the header.
        let result = WolfArchive::open_with_config(&header, None, &ArchiveKeyConfig::empty());
        assert!(
            matches!(result, Err(WolfArchiveError::Protected)),
            "{crypt_version:#x}: {result:?}"
        );
    }
}

#[test]
fn unknown_crypt_versions_below_the_pro_range_stay_unsupported() {
    for crypt_version in [0x0C8, 0x200, 0x3E7] {
        let header = v8_header(crypt_version);
        let result = WolfArchive::open_with_config(&header, None, &ArchiveKeyConfig::empty());
        assert!(
            matches!(result, Err(WolfArchiveError::UnsupportedCryptVersion(v)) if v == crypt_version),
            "{crypt_version:#x}: {result:?}"
        );
    }
}
