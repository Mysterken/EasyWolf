//! Standard runtime container framing parameters for `DXArchive`/WOLF v2-v8
//! compatibility.
//!
//! These are the default framing parameters of the editor's own runtime: the
//! values an archive written with the editor's default settings is framed
//! with. They are compiled in behind the `default-framing` feature and
//! reach the reader through [`ArchiveKeyConfig::builtin_defaults`]; without
//! the feature, the reader starts from [`ArchiveKeyConfig::empty`].

use super::key_config::{ArchiveKeyConfig, LegacySeedSet};

/// The 53-byte framing block of container version `0x14B` (Editor v3.31).
const FRAMING_BLOCK_V331: [u8; 53] = [
    0xCA, 0x08, 0x4C, 0x5D, 0x17, 0x0D, 0xDA, 0xA1, 0xD7, 0x27, 0xC8, 0x41, 0x54, 0x38, 0x82, 0x32,
    0x54, 0xB7, 0xF9, 0x46, 0x8E, 0x13, 0x6B, 0xCA, 0xD0, 0x5C, 0x95, 0x95, 0xE2, 0xDC, 0x03, 0x53,
    0x60, 0x9B, 0x4A, 0x38, 0x17, 0xF3, 0x69, 0x59, 0xA4, 0xC7, 0x9A, 0x43, 0x63, 0xE6, 0x54, 0xAF,
    0xDB, 0xBB, 0x43, 0x58, 0x00,
];

/// The 3-byte framing salt of container version `0x15E` (Editor v3.50).
const FRAMING_SALT_V350: [u8; 3] = *b"958";

/// The classic `DXArchive` parameter of the v2.0x runtime.
const DXA_PARAM_V200: [u8; 11] = [
    0x4C, 0xD9, 0x2A, 0xB7, 0x28, 0x9B, 0xAC, 0x07, 0x3E, 0x77, 0xEC,
];

/// The `DXArchive` v6 parameter of the v2.2x runtime.
const DXA_PARAM_V224: [u8; 11] = [
    0x38, 0x50, 0x40, 0x28, 0x72, 0x4F, 0x21, 0x70, 0x3B, 0x73, 0x35,
];

/// The classic `DXArchive` parameter of the v2.01 runtime.
const DXA_PARAM_V201: [u8; 9] = [0x0F, 0x53, 0xE1, 0x3E, 0x04, 0x37, 0x12, 0x17, 0x60];

/// The framing seed of container version `0x000` (Editor v2.2x).
pub(super) const SEED_V2: &[u8] = b"WLFRPrO!p(;s5((8P@((UFWlu$#5(=";

/// The framing seed of container version `0x12C` (Editor v3.00).
pub(super) const SEED_V300: &[u8] = &[
    0x0F, 0x53, 0xE1, 0x3E, 0x8E, 0xB5, 0x41, 0x91, 0x52, 0x16, 0x55, 0xAE, 0x34, 0xC9, 0x8F, 0x79,
    0x59, 0x2F, 0x59, 0x6B, 0x95, 0x19, 0x9B, 0x1B, 0x35, 0x9A, 0x2F, 0xDE, 0xC9, 0x7C, 0x12, 0x96,
    0xC3, 0x14, 0xB5, 0x0F, 0x53, 0xE1, 0x3E, 0x8E,
];

/// The framing seed of container version `0x13A` (Editor v3.14).
pub(super) const SEED_V314: &[u8] = &[
    0x31, 0xF9, 0x01, 0x36, 0xA3, 0xE3, 0x8D, 0x3C, 0x7B, 0xC3, 0x7D, 0x25, 0xAD, 0x63, 0x28, 0x19,
    0x1B, 0xF7, 0x8E, 0x6C, 0xC4, 0xE5, 0xE2, 0x76, 0x82, 0xEA, 0x4F, 0xED, 0x61, 0xDA, 0xE0, 0x44,
    0x5B, 0xB6, 0x46, 0x3B, 0x06, 0xD5, 0xCE, 0xB6, 0x78, 0x58, 0xD0, 0x7C, 0x82,
];

/// The stream parameter (32 bytes) of container version `0x064`.
const STREAM_PARAM_V064: [u8; 32] = [
    0xC9, 0x82, 0xF8, 0xB4, 0x2C, 0x93, 0x9E, 0x83, 0x0E, 0xBC, 0xBC, 0x92, 0x68, 0x8D, 0x59, 0xA1,
    0x4A, 0x9E, 0x7F, 0xB0, 0xAC, 0xAF, 0x1D, 0x8F, 0x8E, 0xB8, 0x3B, 0x9E, 0xE8, 0x89, 0xD9, 0xAD,
];

/// The stream nonce (12 bytes) of container version `0x064`.
const STREAM_NONCE_V064: [u8; 12] = [
    0xFF, 0xBC, 0x2D, 0xAB, 0x9D, 0x8B, 0x0F, 0xB4, 0xBB, 0x9A, 0x69, 0x85,
];

impl ArchiveKeyConfig {
    /// The standard framing parameters of the editor's runtime: the ten
    /// constants compiled into this crate (the 53-byte block of `0x14B`, the
    /// salt of `0x15E`, three classic `DXArchive` parameters, the seeds of
    /// `0x000`, `0x12C` and `0x13A`, and the stream parameter and nonce of
    /// `0x064`).
    ///
    /// Only present with the `default-framing` feature, which is on by
    /// default.
    #[must_use]
    pub fn builtin_defaults() -> Self {
        Self {
            // The order is the one the runtime tries them in.
            v3_v6_candidates: vec![
                DXA_PARAM_V224.to_vec(),
                DXA_PARAM_V200.to_vec(),
                DXA_PARAM_V201.to_vec(),
            ],
            v8_331_keys: vec![FRAMING_BLOCK_V331],
            v8_350_salts: vec![FRAMING_SALT_V350],
            v8_legacy_seeds: LegacySeedSet {
                v2: vec![SEED_V2.to_vec()],
                v300: vec![SEED_V300.to_vec()],
                v314: vec![SEED_V314.to_vec()],
                chacha: vec![(STREAM_PARAM_V064, STREAM_NONCE_V064)],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_defaults_are_the_ten_constants() {
        let defaults = ArchiveKeyConfig::builtin_defaults();
        assert_eq!(defaults.v3_v6_candidates.len(), 3);
        assert_eq!(defaults.v8_331_keys, [FRAMING_BLOCK_V331]);
        assert_eq!(defaults.v8_350_salts, [FRAMING_SALT_V350]);
        assert_eq!(defaults.v8_legacy_seeds.v2.len(), 1);
        assert_eq!(defaults.v8_legacy_seeds.v300.len(), 1);
        assert_eq!(defaults.v8_legacy_seeds.v314.len(), 1);
        assert_eq!(
            defaults.v8_legacy_seeds.chacha,
            [(STREAM_PARAM_V064, STREAM_NONCE_V064)]
        );
        assert_eq!(FRAMING_BLOCK_V331.len(), 53);
        assert_eq!(FRAMING_SALT_V350.len(), 3);
    }

    #[test]
    fn the_platform_default_is_the_builtin_defaults() {
        assert_eq!(
            ArchiveKeyConfig::platform_default(),
            ArchiveKeyConfig::builtin_defaults()
        );
    }
}
