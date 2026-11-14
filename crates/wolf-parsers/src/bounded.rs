//! Reads of untrusted length fields, bounded before anything is allocated.
//!
//! Every count and size in a WOLF binary comes from the file itself. These helpers
//! reject implausible values up front, so a corrupt file yields an error instead of
//! a multi-GiB allocation abort.

use std::io::{Read, Seek};

use binrw::BinRead;

use crate::error::{ParserError, ParserResult};

/// LZ4 cannot expand data by more than ~255x; a larger declared size is corrupt.
pub(crate) const LZ4_MAX_RATIO: usize = 255;

/// Widens a `u32` length to `usize`; saturates on a target narrower than 32 bits,
/// where such a length cannot be satisfied anyway.
pub(crate) fn u32_to_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Reads a `u32` count or length field and rejects values above `max`.
pub(crate) fn read_count<R: Read + Seek>(
    reader: &mut R,
    file: &'static str,
    what: &str,
    max: usize,
) -> ParserResult<usize> {
    let count = u32_to_usize(u32::read_le(reader)?);
    if count > max {
        return Err(ParserError::CorruptedData {
            file,
            details: format!("Excessive {what}: {count} (max {max})"),
        });
    }
    Ok(count)
}

/// Reads `[dec_size: u32] [enc_size: u32] [lz4 block: enc_size]` and decompresses it.
pub(crate) fn read_lz4_envelope<R: Read + Seek>(
    reader: &mut R,
    file: &'static str,
) -> ParserResult<Vec<u8>> {
    let dec_size = u32_to_usize(u32::read_le(reader)?);
    let enc_declared = u32::read_le(reader)?;
    let enc_size = u32_to_usize(enc_declared);

    if dec_size > enc_size.saturating_mul(LZ4_MAX_RATIO) {
        return Err(ParserError::CorruptedData {
            file,
            details: format!(
                "LZ4 sizes inconsistent: {enc_size} bytes cannot expand to {dec_size}"
            ),
        });
    }
    let mut compressed = Vec::new();
    reader
        .by_ref()
        .take(u64::from(enc_declared))
        .read_to_end(&mut compressed)?;
    if compressed.len() != enc_size {
        return Err(ParserError::CorruptedData {
            file,
            details: format!(
                "LZ4 block declared {enc_size} bytes, only {} available",
                compressed.len()
            ),
        });
    }

    Ok(lz4_flex::block::decompress(&compressed, dec_size)?)
}
