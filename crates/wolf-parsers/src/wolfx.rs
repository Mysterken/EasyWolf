//! Keyless wrapped fonts (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`), unwrapped in memory.
//!
//! A creator can ship a commercial font wrapped in a `.wolfx` container. When the wrapping took
//! no passphrase and refers to no game variable, the container opens with parameters every copy
//! of the runtime shares, so the font the creator chose can be shown to the player.
//!
//! The boundaries of that reading are fixed:
//!
//! - **Fonts only.** The result is returned only when it starts with a TrueType, OpenType or
//!   collection header. A `.wolfx` file wrapping anything else is never returned, whatever its
//!   name says.
//! - **Keyless only.** A container that needs a passphrase or refers to a game variable is
//!   refused with [`WolfxFontError::KeyedContainerUnsupported`]; no key is ever derived,
//!   stored or searched for.
//! - **Memory only.** [`unwrap_wolfx_font`] returns an owned buffer for the font loader and
//!   nothing here writes a file.
//! - **Without the `default-framing` feature** the shared parameters are not compiled in, and
//!   every call returns [`WolfxFontError::DisabledWithoutDefaultFraming`]; the caller falls
//!   back to a standard font.

use thiserror::Error;

/// Why a wrapped font could not be unwrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum WolfxFontError {
    /// The `default-framing` feature is off, so no wrapped font can be opened.
    #[error("wrapped fonts cannot be opened: the `default-framing` feature is off")]
    DisabledWithoutDefaultFraming,
    /// The bytes are too short, or do not open with the container magic.
    #[error("not a wrapped font: wrong magic or too short")]
    InvalidMagicOrLength,
    /// The container needs a passphrase or refers to a game variable.
    #[error("the wrapped font is keyed, which is not supported")]
    KeyedContainerUnsupported,
    /// The container failed its own consistency checks (corrupt or truncated).
    #[error("the wrapped font failed its integrity checks")]
    IntegrityCheckFailed,
    /// The unwrapped bytes are not a TrueType, OpenType or collection font.
    #[error("the wrapped file does not hold a TrueType, OpenType or collection font")]
    UnsupportedFontPayload,
}

/// Unwraps the keyless wrapped font `bytes` (the whole `.wolfx` file) into the plain font file
/// (TrueType, OpenType or collection) it wraps.
///
/// The result lives in memory only. A file that is not a keyless wrapped font, is corrupt, or
/// wraps something other than a font is an error, and no byte of it is returned.
///
/// # Errors
///
/// See [`WolfxFontError`]; with the `default-framing` feature off the error is always
/// [`WolfxFontError::DisabledWithoutDefaultFraming`].
pub fn unwrap_wolfx_font(bytes: &[u8]) -> Result<Vec<u8>, WolfxFontError> {
    #[cfg(feature = "default-framing")]
    {
        keyless::unwrap(bytes)
    }
    #[cfg(not(feature = "default-framing"))]
    {
        let _ = bytes;
        Err(WolfxFontError::DisabledWithoutDefaultFraming)
    }
}

/// The keyless container reader, with the shared parameters compiled in.
#[cfg(feature = "default-framing")]
mod keyless {
    use super::WolfxFontError;

    type Result<T> = core::result::Result<T, WolfxFontError>;

    /// The 64 bytes every keyless container is built around: they seed the pad and are the text
    /// the header's linked chain must spell.
    pub(super) const KEY: [u8; 64] = [
        0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0x6c, 0x6c, 0x6c, 0x6c, 0x6c, 0x6c, 0xdf, 0x35, 0x35, 0x35,
        0x35, 0x35, 0xf0, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0xcd, 0x16, 0x9a, 0x9a, 0x9a, 0x9a, 0xba,
        0x3a, 0xc3, 0xc3, 0xc3, 0xc3, 0xc3, 0xa3, 0xe5, 0x9b, 0x9b, 0x9b, 0x9b, 0x9b, 0x19, 0xd8,
        0xd8, 0xd8, 0xd8, 0xd8, 0xd8, 0x08, 0x55, 0x55, 0x55, 0x55, 0x55, 0x97, 0xf5, 0xf5, 0xf5,
        0xf5, 0xf5, 0x4e, 0x98,
    ];

    /// The container magic.
    const MAGIC: &[u8] = b"WOLFX";
    /// Length of the header region the linked chain lives in.
    pub(super) const HEADER_LEN: usize = 0x200;
    /// Offset of the first font byte: the header plus the first two `KEY` bytes.
    pub(super) const PAYLOAD_START: usize = 852;
    /// The first usable node of the linked chain.
    pub(super) const FIRST_NODE: usize = 0x14;
    /// Length of the XOR pad.
    pub(super) const PAD_LEN: usize = 256;
    /// Offset of the five sample bytes inside the decoded header.
    pub(super) const SAMPLE_START: usize = 15;
    /// Offset of the five identifier bytes in the file.
    pub(super) const ID_START: usize = 10;
    /// Mask applied to the start node byte (`KEY[12]`).
    pub(super) const NODE_MASK: u8 = 0x35;
    /// Mask applied to the number-variable identifier (the hash of an empty passphrase).
    pub(super) const NUMBER_MASK: u32 = 0x0081_81c5;
    /// Smallest string-variable identifier that is not a live game variable.
    const MIN_STRING_ID: u16 = 10_000;
    /// Smallest number-variable identifier that is not a live game variable.
    const MIN_NUMBER_ID: u32 = 1_000_000;
    /// The pad phase at which the font bytes start.
    pub(super) const PAYLOAD_PHASE: usize = (PAYLOAD_START - ID_START) % PAD_LEN;
    /// The headers of the font files that may be returned.
    const FONT_MAGICS: [&[u8]; 4] = [&[0x00, 0x01, 0x00, 0x00], b"OTTO", b"ttcf", b"true"];

    /// The 32-bit FNV-1a hash of `bytes`, big-endian.
    pub(super) fn fnv1a_be(bytes: &[u8]) -> [u8; 4] {
        let mut hash = 0x811c_9dc5_u32;
        for &byte in bytes {
            hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
        }
        hash.to_be_bytes()
    }

    /// `byte` as a signed byte sign-extended to 32 bits.
    fn sign_extend(byte: u8) -> u32 {
        u32::from_ne_bytes(i32::from(i8::from_ne_bytes([byte])).to_ne_bytes())
    }

    /// The first stage of the pad: a linear congruential generator.
    fn lcg_pad(seed: u32) -> Vec<u8> {
        let mut state = seed ^ KEY.iter().fold(0, |acc, &byte| acc ^ sign_extend(byte));
        (0..PAD_LEN)
            .map(|_| {
                let next = state.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
                state = if next == u32::MAX { 0 } else { next };
                let [low, ..] = state.to_le_bytes();
                low
            })
            .collect()
    }

    /// Unwraps the keyless container `raw` into the font it holds.
    pub(super) fn unwrap(raw: &[u8]) -> Result<Vec<u8>> {
        if raw.len() <= PAYLOAD_START || !raw.starts_with(MAGIC) {
            return Err(WolfxFontError::InvalidMagicOrLength);
        }
        let (seed, start_node) = read_header(raw)?;
        let pad = derive_pad(raw, seed)?;
        let header = decrypt_header(raw, &pad)?;
        if !chain_spells_key(&header, start_node) {
            return Err(WolfxFontError::IntegrityCheckFailed);
        }
        let payload = decrypt_payload(raw, &pad)?;
        if !samples_match(&header, &payload) {
            return Err(WolfxFontError::IntegrityCheckFailed);
        }
        if !FONT_MAGICS.iter().any(|magic| payload.starts_with(magic)) {
            return Err(WolfxFontError::UnsupportedFontPayload);
        }
        Ok(payload)
    }

    /// The pad seed and the first node of the chain.
    fn read_header(raw: &[u8]) -> Result<(u32, usize)> {
        let Some([s0, s1, s2, s3, node, ..]) = raw.get(MAGIC.len()..) else {
            return Err(WolfxFontError::InvalidMagicOrLength);
        };
        let [m0, m1, m2, m3] = fnv1a_be(&KEY);
        let seed = u32::from_be_bytes([s0 ^ m0, s1 ^ m1, s2 ^ m2, s3 ^ m3]);
        let start_node = usize::from(node ^ NODE_MASK);
        if start_node < FIRST_NODE {
            return Err(WolfxFontError::KeyedContainerUnsupported);
        }
        Ok((seed, start_node))
    }

    /// The final pad: the generator output mixed with the two variable identifiers, which must
    /// not name a live game variable.
    fn derive_pad(raw: &[u8], seed: u32) -> Result<Vec<u8>> {
        let mut pad = lcg_pad(seed);
        let cipher = raw
            .get(ID_START..)
            .ok_or(WolfxFontError::InvalidMagicOrLength)?;
        let mut ids = [0_u8; 5];
        for ((id, byte), mask) in ids.iter_mut().zip(cipher).zip(&pad) {
            *id = byte ^ mask;
        }
        let [string_hi, string_lo, n0, n1, n2] = ids;
        if u16::from_be_bytes([string_hi, string_lo]) < MIN_STRING_ID {
            return Err(WolfxFontError::KeyedContainerUnsupported);
        }
        for (index, byte) in pad.iter_mut().enumerate() {
            *byte ^= if index & 1 == 0 { string_hi } else { string_lo };
        }
        let number = u32::from_be_bytes([0, n0, n1, n2]) ^ NUMBER_MASK;
        if number < MIN_NUMBER_ID {
            return Err(WolfxFontError::KeyedContainerUnsupported);
        }
        let [_, b0, b1, b2] = number.to_be_bytes();
        for (byte, mask) in pad.iter_mut().zip([b0, b1, b2].into_iter().cycle()) {
            *byte ^= mask;
        }
        Ok(pad)
    }

    /// The header region with everything after the identifiers decoded.
    fn decrypt_header(raw: &[u8], pad: &[u8]) -> Result<Vec<u8>> {
        let mut header = raw
            .get(..HEADER_LEN)
            .ok_or(WolfxFontError::InvalidMagicOrLength)?
            .to_vec();
        let phase = SAMPLE_START.saturating_sub(ID_START);
        for (byte, mask) in header
            .iter_mut()
            .skip(SAMPLE_START)
            .zip(pad.iter().cycle().skip(phase))
        {
            *byte ^= mask;
        }
        Ok(header)
    }

    /// Whether the chain of `(next, character)` pairs that starts at `start` spells `KEY`.
    fn chain_spells_key(header: &[u8], start: usize) -> bool {
        let mut visited = [false; 256];
        let mut spelled = Vec::with_capacity(KEY.len());
        let mut node = start;
        while node >= FIRST_NODE {
            let Some(seen) = visited.get_mut(node) else {
                break;
            };
            if *seen {
                break;
            }
            *seen = true;
            let slot = node.saturating_mul(2);
            let (Some(&next), Some(&character)) = (
                header.get(slot.saturating_sub(2)),
                header.get(slot.saturating_sub(1)),
            ) else {
                return false;
            };
            if character != 0 {
                spelled.push(character);
            }
            node = usize::from(next);
        }
        spelled == KEY
    }

    /// The font bytes, decoded.
    fn decrypt_payload(raw: &[u8], pad: &[u8]) -> Result<Vec<u8>> {
        let body = raw
            .get(PAYLOAD_START..)
            .ok_or(WolfxFontError::InvalidMagicOrLength)?;
        Ok(body
            .iter()
            .zip(pad.iter().cycle().skip(PAYLOAD_PHASE))
            .map(|(byte, mask)| byte ^ mask)
            .collect())
    }

    /// Whether the five sample bytes of the header equal the font bytes at the quarter points.
    pub(super) fn samples_match(header: &[u8], payload: &[u8]) -> bool {
        let Some(expected) = header.get(SAMPLE_START..SAMPLE_START.saturating_add(5)) else {
            return false;
        };
        let Some(span) = u64::try_from(payload.len())
            .ok()
            .and_then(|len| len.checked_sub(1))
        else {
            return false;
        };
        expected.iter().zip(0_u64..5).all(|(&want, quarter)| {
            quarter
                .checked_mul(span)
                .and_then(|scaled| scaled.checked_div(4))
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| payload.get(index))
                == Some(&want)
        })
    }
}

/// A synthetic encoder for the wrapped-font container, for the tests of this crate and of the
/// crates above it (the `test-support` feature). It builds the container independently of the
/// reader, from a font the caller made up; no game data is involved.
#[cfg(all(any(test, feature = "test-support"), feature = "default-framing"))]
pub mod test_support {
    use super::keyless::{HEADER_LEN, KEY, NODE_MASK, NUMBER_MASK, PAYLOAD_START, fnv1a_be};

    /// A synthetic font file that starts with `magic`.
    pub fn font_with(magic: &[u8], len: usize) -> Vec<u8> {
        let mut font = magic.to_vec();
        font.extend((0..len).map(|i| u8::try_from((i * 7 + 3) % 251).unwrap()));
        font
    }

    /// Where the synthetic chain starts.
    pub const CHAIN_START: usize = 0x14;
    /// Distance between two nodes of the synthetic chain.
    pub const CHAIN_STRIDE: usize = 3;

    /// What a synthetic container is built from.
    pub struct Wrap {
        /// The seed of the pad.
        pub seed: u32,
        /// The string-variable identifier.
        pub string_id: u16,
        /// The number-variable identifier (24 bits).
        pub number_id: u32,
        /// The start node as the decoder sees it.
        pub start_node: u8,
    }

    impl Wrap {
        /// A keyless container.
        pub fn keyless() -> Self {
            Self {
                seed: 0x1234_5678,
                string_id: 10_000,
                number_id: 1_000_000,
                start_node: u8::try_from(CHAIN_START).unwrap(),
            }
        }
    }

    /// An independent encoder: wraps `font` the way the decoder expects.
    pub fn wrap(font: &[u8], spec: &Wrap) -> Vec<u8> {
        let mut raw = vec![0x5a_u8; PAYLOAD_START];
        raw.extend_from_slice(font);
        raw[..5].copy_from_slice(b"WOLFX");
        // Seed and start node.
        let mask = fnv1a_be(&KEY);
        for (i, byte) in spec.seed.to_be_bytes().iter().enumerate() {
            raw[5 + i] = byte ^ mask[i];
        }
        raw[9] = spec.start_node ^ NODE_MASK;
        // The pad, built from scratch.
        let mut state = spec.seed
            ^ KEY
                .iter()
                .fold(0_u32, |acc, &b| acc ^ (i32::from(b as i8) as u32));
        let mut pad = Vec::new();
        for _ in 0..256 {
            let next = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state = if next == u32::MAX { 0 } else { next };
            let [low, ..] = state.to_le_bytes();
            pad.push(low);
        }
        // Identifiers.
        let [hi, lo] = spec.string_id.to_be_bytes();
        let stored = (spec.number_id ^ NUMBER_MASK).to_be_bytes();
        let ids = [hi, lo, stored[1], stored[2], stored[3]];
        for (i, id) in ids.iter().enumerate() {
            raw[10 + i] = id ^ pad[i];
        }
        for (i, byte) in pad.iter_mut().enumerate() {
            *byte ^= ids[i & 1];
        }
        let number = spec.number_id.to_be_bytes();
        for (i, byte) in pad.iter_mut().enumerate() {
            *byte ^= number[1 + i % 3];
        }
        // The plain header: the chain and the samples.
        let mut header = vec![0_u8; HEADER_LEN];
        for (k, &ch) in KEY.iter().enumerate() {
            let node = CHAIN_START + k * CHAIN_STRIDE;
            header[node * 2 - 2] = if k + 1 < KEY.len() {
                u8::try_from(node + CHAIN_STRIDE).unwrap()
            } else {
                0
            };
            header[node * 2 - 1] = ch;
        }
        for s in 0..5 {
            header[15 + s] = font[s * (font.len() - 1) / 4];
        }
        for k in 15..HEADER_LEN {
            raw[k] = header[k] ^ pad[(k - 10) % 256];
        }
        for (k, &byte) in font.iter().enumerate() {
            raw[PAYLOAD_START + k] = byte ^ pad[(PAYLOAD_START - 10 + k) % 256];
        }
        raw
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(feature = "default-framing"))]
    use super::*;

    #[cfg(not(feature = "default-framing"))]
    #[test]
    fn without_default_framing_every_call_is_disabled() {
        assert_eq!(
            unwrap_wolfx_font(b"WOLFX"),
            Err(WolfxFontError::DisabledWithoutDefaultFraming)
        );
        assert_eq!(
            unwrap_wolfx_font(&[]),
            Err(WolfxFontError::DisabledWithoutDefaultFraming)
        );
    }

    #[cfg(feature = "default-framing")]
    mod keyless_tests {
        use super::super::keyless::*;
        use super::super::test_support::*;
        use super::super::*;

        #[test]
        fn the_compiled_parameters_are_consistent() {
            // The 64-byte schedule of an empty passphrase, re-derived.
            let mut key = [0xaa_u8; 64];
            for _ in 0..5 {
                for i in 0..64 {
                    let v = (key[(i + 7) % 64] ^ key[i]).wrapping_add(key[(i + 13) % 64]);
                    key[i] = v.rotate_left(1);
                }
            }
            for byte in &mut key {
                if *byte == 0 {
                    *byte = 1;
                }
            }
            assert_eq!(key, KEY);
            assert_eq!(fnv1a_be(&KEY), [0xd2, 0x80, 0xe5, 0x51]);
            assert_eq!(fnv1a_be(b""), [0x81, 0x1c, 0x9d, 0xc5]);
            assert_eq!(
                PAYLOAD_START,
                HEADER_LEN + usize::from(KEY[0]) + usize::from(KEY[1])
            );
            assert_eq!(NODE_MASK, KEY[12]);
            assert_eq!(NUMBER_MASK, 0x0081_1c00 ^ 0x0000_9dc5);
            assert_eq!(FIRST_NODE, 0x14);
        }

        #[test]
        fn every_font_container_round_trips() {
            let magics: [&[u8]; 4] = [&[0, 1, 0, 0], b"OTTO", b"ttcf", b"true"];
            for magic in magics {
                for len in [1_usize, 5, 255, 256, 257, 4000] {
                    let font = font_with(magic, len);
                    let raw = wrap(&font, &Wrap::keyless());
                    assert_eq!(unwrap_wolfx_font(&raw).as_deref(), Ok(font.as_slice()));
                }
            }
        }

        #[test]
        fn another_seed_and_number_identifier_round_trip() {
            let font = font_with(b"OTTO", 700);
            let wrapped = Wrap {
                seed: 0xdead_beef,
                string_id: 0xffee,
                number_id: 0x00ff_ffff,
                start_node: u8::try_from(CHAIN_START).unwrap(),
            };
            assert_eq!(
                unwrap_wolfx_font(&wrap(&font, &wrapped)).as_deref(),
                Ok(font.as_slice())
            );
        }

        #[test]
        fn a_string_variable_identifier_is_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            for string_id in [0_u16, 1, 9_999] {
                let wrapped = Wrap {
                    string_id,
                    ..Wrap::keyless()
                };
                assert_eq!(
                    unwrap_wolfx_font(&wrap(&font, &wrapped)),
                    Err(WolfxFontError::KeyedContainerUnsupported)
                );
            }
        }

        #[test]
        fn a_number_variable_identifier_is_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            for number_id in [0_u32, 1, 999_999] {
                let wrapped = Wrap {
                    number_id,
                    ..Wrap::keyless()
                };
                assert_eq!(
                    unwrap_wolfx_font(&wrap(&font, &wrapped)),
                    Err(WolfxFontError::KeyedContainerUnsupported)
                );
            }
        }

        #[test]
        fn a_start_node_below_the_first_slot_is_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            for start_node in [0_u8, 1, 0x13] {
                let wrapped = Wrap {
                    start_node,
                    ..Wrap::keyless()
                };
                assert_eq!(
                    unwrap_wolfx_font(&wrap(&font, &wrapped)),
                    Err(WolfxFontError::KeyedContainerUnsupported)
                );
            }
        }

        #[test]
        fn a_corrupt_chain_is_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            let good = wrap(&font, &Wrap::keyless());
            // A character of the chain, then a link, then the start node itself.
            for offset in [CHAIN_START * 2 - 1, CHAIN_START * 2 - 2, 9] {
                let mut raw = good.clone();
                raw[offset] ^= 0x01;
                assert_eq!(
                    unwrap_wolfx_font(&raw),
                    Err(WolfxFontError::IntegrityCheckFailed),
                    "offset {offset}"
                );
            }
        }

        #[test]
        fn a_corrupt_sample_is_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            let good = wrap(&font, &Wrap::keyless());
            // A sample byte of the header, then font bytes at two of the quarter points.
            let quarter = (font.len() - 1) / 4;
            for offset in [
                15,
                19,
                PAYLOAD_START + quarter,
                PAYLOAD_START + font.len() - 1,
            ] {
                let mut raw = good.clone();
                raw[offset] ^= 0x80;
                assert_eq!(
                    unwrap_wolfx_font(&raw),
                    Err(WolfxFontError::IntegrityCheckFailed),
                    "offset {offset}"
                );
            }
        }

        #[test]
        fn a_wrapped_file_that_is_not_a_font_is_refused() {
            let png = font_with(b"\x89PNG\r\n\x1a\n", 900);
            assert_eq!(
                unwrap_wolfx_font(&wrap(&png, &Wrap::keyless())),
                Err(WolfxFontError::UnsupportedFontPayload)
            );
            // A font header that is one byte off.
            let almost = font_with(b"OTTP", 300);
            assert_eq!(
                unwrap_wolfx_font(&wrap(&almost, &Wrap::keyless())),
                Err(WolfxFontError::UnsupportedFontPayload)
            );
        }

        #[test]
        fn short_or_foreign_bytes_are_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            let good = wrap(&font, &Wrap::keyless());
            assert_eq!(
                unwrap_wolfx_font(&[]),
                Err(WolfxFontError::InvalidMagicOrLength)
            );
            assert_eq!(
                unwrap_wolfx_font(&good[..PAYLOAD_START]),
                Err(WolfxFontError::InvalidMagicOrLength)
            );
            let mut wrong_magic = good.clone();
            wrong_magic[4] = b'Y';
            assert_eq!(
                unwrap_wolfx_font(&wrong_magic),
                Err(WolfxFontError::InvalidMagicOrLength)
            );
            assert_eq!(
                unwrap_wolfx_font(&font),
                Err(WolfxFontError::InvalidMagicOrLength)
            );
        }

        #[test]
        fn a_truncated_font_is_refused() {
            let font = font_with(&[0, 1, 0, 0], 600);
            let good = wrap(&font, &Wrap::keyless());
            // The samples sit at the quarter points of the real length.
            let result = unwrap_wolfx_font(&good[..good.len() - 100]);
            assert_eq!(result, Err(WolfxFontError::IntegrityCheckFailed));
        }

        #[test]
        fn samples_match_uses_integer_quarter_points() {
            let payload: Vec<u8> = (0..=10).collect();
            let mut header = vec![0_u8; HEADER_LEN];
            // Quarter points of an 11-byte payload: 0, 2, 5, 7, 10.
            header[15..20].copy_from_slice(&[0, 2, 5, 7, 10]);
            assert!(samples_match(&header, &payload));
            header[17] = 4;
            assert!(!samples_match(&header, &payload));
        }
    }
}
