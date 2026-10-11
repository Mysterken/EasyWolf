//! Length-prefixed Shift-JIS (CP932) strings as stored in `.dat` / `.mps` files.

use std::io::{Read, Seek};

use binrw::{BinRead, BinResult};
use encoding_rs::SHIFT_JIS;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WolfString(pub String);

impl WolfString {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for WolfString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Decodes Shift-JIS bytes, stripping a single trailing null terminator if present.
/// Malformed sequences are replaced with U+FFFD rather than failing.
pub fn decode_shift_jis(bytes: &[u8]) -> String {
    let slice = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let (cow, _encoding, _malformed) = SHIFT_JIS.decode(slice);
    cow.into_owned()
}

/// Reads the raw bytes of a length-prefixed string, `[len: u32] [bytes: len]`,
/// without decoding them. Use this for fields that hold binary data in string slots.
pub fn read_wolf_bytes<R: Read + Seek>(
    reader: &mut R,
    endian: binrw::Endian,
) -> BinResult<Vec<u8>> {
    let len = u32::read_options(reader, endian, ())?;
    // Read through `take` instead of pre-allocating `len` bytes, so a corrupted
    // length prefix yields an EOF error instead of a multi-GiB allocation.
    let mut buf = Vec::new();
    reader.by_ref().take(u64::from(len)).read_to_end(&mut buf)?;
    if buf.len() != len as usize {
        return Err(binrw::Error::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            format!(
                "WolfString declared {len} bytes, only {} available",
                buf.len()
            ),
        )));
    }
    Ok(buf)
}

/// Custom `BinRead` implementation for length-prefixed Shift-JIS strings:
/// [len: u32] [bytes: len]
impl BinRead for WolfString {
    type Args<'a> = ();

    fn read_options<R: Read + Seek>(
        reader: &mut R,
        endian: binrw::Endian,
        _args: Self::Args<'_>,
    ) -> BinResult<Self> {
        let buf = read_wolf_bytes(reader, endian)?;
        Ok(WolfString(decode_shift_jis(&buf)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::io::Cursor;

    #[test]
    fn decodes_empty_string() {
        let mut cursor = Cursor::new([0u8, 0, 0, 0]);
        let s = WolfString::read_le(&mut cursor).unwrap();
        assert_eq!(s.as_str(), "");
    }

    #[test]
    fn decodes_null_terminated_shift_jis() {
        // "マップ" in Shift-JIS followed by a null terminator.
        let bytes = [7u8, 0, 0, 0, 0x83, 0x7D, 0x83, 0x62, 0x83, 0x76, 0x00];
        let s = WolfString::read_le(&mut Cursor::new(bytes)).unwrap();
        assert_eq!(s.as_str(), "マップ");
    }

    #[test]
    fn truncated_string_is_an_error() {
        let bytes = [0xFFu8, 0xFF, 0xFF, 0xFF, b'a', b'b'];
        let result = WolfString::read_le(&mut Cursor::new(bytes));
        assert!(result.is_err());
    }
}
