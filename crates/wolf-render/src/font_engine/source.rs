//! What tells one loaded font from another.

use crate::font_data::{FontData, FontInput};

/// Which bytes and which face of them a font was parsed from: the file's length, a hash of
/// all of its bytes and the collection index. Two loads with the same source are the same font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FontSource {
    pub(super) len: usize,
    pub(super) hash: u64,
    pub(super) index: u32,
    /// Whether the face draws its ASCII in half-width forms.
    pub(super) half_width: bool,
    /// Whether the face covers the font beneath it ([`FontEngine::cover_with_stand_in`]).
    pub(super) stand_in: bool,
}

impl FontSource {
    /// [`Self::of`] the bytes of `input`. A mapped file is known by its length and its start,
    /// where its table directory holds a checksum of every table: reading all of it would bring
    /// all of it into memory.
    pub(super) fn of_input(input: FontInput<'_>, index: u32) -> Self {
        const MAPPED_PREFIX: usize = 64 << 10;
        if !input.shared.is_some_and(FontData::is_mapped) {
            return Self::of(input.bytes, index);
        }
        let head = input.bytes.get(..MAPPED_PREFIX).unwrap_or(input.bytes);
        Self {
            len: input.bytes.len(),
            ..Self::of(head, index)
        }
    }

    pub(super) fn of(bytes: &[u8], index: u32) -> Self {
        // FxHash over 8-byte words: not cryptographic, but a file of 30 MiB hashes in a few
        // milliseconds, which parsing it again would not.
        const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        let mut hash = 0u64;
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            hash = (hash.rotate_left(5) ^ u64::from_le_bytes(*word)).wrapping_mul(SEED);
        }
        for &byte in rest {
            hash = (hash.rotate_left(5) ^ u64::from(byte)).wrapping_mul(SEED);
        }
        Self {
            len: bytes.len(),
            hash,
            index,
            half_width: false,
            stand_in: false,
        }
    }
}
