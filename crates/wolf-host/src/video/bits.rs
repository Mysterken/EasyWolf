// crates/wolf-host/src/video/bits.rs
//! The most-significant-bit-first reader of Theora packets.

use super::VideoError;

/// Reads bits from a packet, most significant bit of each byte first.
pub(super) struct BitReader<'a> {
    data: &'a [u8],
    /// The next bit to read, counted from the start of `data`.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// One bit; past the end of the packet is an error.
    pub(super) fn bit(&mut self) -> Result<u32, VideoError> {
        let byte = *self.data.get(self.pos / 8).ok_or(VideoError::Truncated)?;
        let shift = 7 - (self.pos % 8);
        self.pos += 1;
        Ok(u32::from((byte >> shift) & 1))
    }

    /// Whether the next bit is set.
    pub(super) fn flag(&mut self) -> Result<bool, VideoError> {
        Ok(self.bit()? != 0)
    }

    /// `count` (at most 32) bits as an unsigned number, first bit highest.
    pub(super) fn bits(&mut self, count: u32) -> Result<u32, VideoError> {
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.bit()?;
        }
        Ok(value)
    }

    /// `count` bits as an index.
    pub(super) fn index(&mut self, count: u32) -> Result<usize, VideoError> {
        usize::try_from(self.bits(count)?).map_err(|_| VideoError::Malformed("index"))
    }

    /// A field of at most 8 bits.
    pub(super) fn byte_of(&mut self, count: u32) -> Result<u8, VideoError> {
        u8::try_from(self.bits(count)?).map_err(|_| VideoError::Malformed("field"))
    }

    /// One whole byte.
    pub(super) fn byte(&mut self) -> Result<u8, VideoError> {
        self.byte_of(8)
    }
}
