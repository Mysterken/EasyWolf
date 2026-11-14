//! Length-prefixed string decoding for WOLF RPG files, supporting both
//! legacy Shift-JIS (CP932) and modern UTF-8 encodings.

use std::io::{Read, Seek};

use binrw::{BinRead, BinResult};
use encoding_rs::SHIFT_JIS;

/// Mode byte marking a UTF-8 (WOLF RPG 3.x+) file.
const MODE_UTF8: u8 = 0x55;

/// Text encoding of a WOLF RPG file, selected by its mode byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WolfEncoding {
    /// WOLF RPG 2.x (mode `0x00`): Shift-JIS (CP932 / Windows-31J).
    #[default]
    ShiftJis,
    /// WOLF RPG 3.x+ (mode `0x55`).
    Utf8,
}

impl WolfEncoding {
    /// Returns [`Self::Utf8`] when `is_utf8` is true, else [`Self::ShiftJis`].
    pub fn from_is_utf8(is_utf8: bool) -> Self {
        if is_utf8 { Self::Utf8 } else { Self::ShiftJis }
    }

    /// Returns the encoding a file's mode byte selects: `0x55` is UTF-8, anything else Shift-JIS.
    pub fn from_mode_byte(mode: u8) -> Self {
        Self::from_is_utf8(mode == MODE_UTF8)
    }
}

/// A decoded WOLF RPG string, always valid UTF-8 whatever the file's encoding.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WolfString(pub String);

impl WolfString {
    /// Wraps `s` as a `WolfString`.
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// Returns the string as a `&str`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Decodes `bytes` with `encoding`, stripping a single trailing null terminator
    /// if present. Malformed sequences are replaced with U+FFFD rather than failing.
    pub fn decode(bytes: &[u8], encoding: WolfEncoding) -> Self {
        let slice = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        match encoding {
            WolfEncoding::Utf8 => Self(String::from_utf8_lossy(slice).into_owned()),
            WolfEncoding::ShiftJis => {
                let (cow, _encoding, _malformed) = SHIFT_JIS.decode(slice);
                Self(cow.into_owned())
            }
        }
    }

    /// Reads a length-prefixed string, `[len: u32] [bytes: len]`, and decodes it
    /// with `encoding`.
    pub fn read_with_encoding<R: Read + Seek>(
        reader: &mut R,
        endian: binrw::Endian,
        encoding: WolfEncoding,
    ) -> BinResult<Self> {
        let buf = read_wolf_bytes(reader, endian)?;
        Ok(Self::decode(&buf, encoding))
    }
}

impl std::fmt::Display for WolfString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Decodes Shift-JIS bytes, stripping a single trailing null terminator if present.
pub fn decode_shift_jis(bytes: &[u8]) -> String {
    WolfString::decode(bytes, WolfEncoding::ShiftJis).0
}

/// Encodes `text` as Shift-JIS (`CP932`); characters it cannot hold become
/// numeric character references, as `encoding_rs` writes them.
pub fn encode_shift_jis(text: &str) -> Vec<u8> {
    SHIFT_JIS.encode(text).0.into_owned()
}

/// The bytes `c` takes in `encoding`. A character Shift-JIS cannot hold
/// counts as a double-byte one.
pub fn encoded_len(c: char, encoding: WolfEncoding) -> usize {
    match encoding {
        WolfEncoding::Utf8 => c.len_utf8(),
        WolfEncoding::ShiftJis => {
            let mut buf = [0; 4];
            let (bytes, _, unmappable) = SHIFT_JIS.encode(c.encode_utf8(&mut buf));
            if unmappable { 2 } else { bytes.len() }
        }
    }
}

/// Decodes UTF-8 bytes, stripping a single trailing null terminator if present.
pub fn decode_utf8(bytes: &[u8]) -> String {
    WolfString::decode(bytes, WolfEncoding::Utf8).0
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
    if buf.len() != crate::bounded::u32_to_usize(len) {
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

/// `BinRead` for length-prefixed strings. Defaults to Shift-JIS for backward
/// compatibility; use [`WolfString::read_with_encoding`] when the file's mode is known.
impl BinRead for WolfString {
    type Args<'a> = ();

    fn read_options<R: Read + Seek>(
        reader: &mut R,
        endian: binrw::Endian,
        _args: Self::Args<'_>,
    ) -> BinResult<Self> {
        Self::read_with_encoding(reader, endian, WolfEncoding::ShiftJis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use binrw::Endian;
    use pretty_assertions::assert_eq;
    use std::io::Cursor;

    /// "マップ" in Shift-JIS.
    const MAP_SJIS: [u8; 6] = [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76];
    /// "マップ" in UTF-8.
    const MAP_UTF8: [u8; 9] = [0xE3, 0x83, 0x9E, 0xE3, 0x83, 0x83, 0xE3, 0x83, 0x97];

    /// Encodes `bytes` as a null-terminated, length-prefixed string.
    fn prefixed(bytes: &[u8]) -> Vec<u8> {
        let len = u32::try_from(bytes.len() + 1).unwrap();
        let mut out = len.to_le_bytes().to_vec();
        out.extend_from_slice(bytes);
        out.push(0);
        out
    }

    fn read(bytes: &[u8], encoding: WolfEncoding) -> BinResult<WolfString> {
        WolfString::read_with_encoding(&mut Cursor::new(bytes), Endian::Little, encoding)
    }

    #[test]
    fn encoding_from_mode() {
        assert_eq!(WolfEncoding::from_mode_byte(0x55), WolfEncoding::Utf8);
        assert_eq!(WolfEncoding::from_mode_byte(0x00), WolfEncoding::ShiftJis);
        assert_eq!(WolfEncoding::from_is_utf8(true), WolfEncoding::Utf8);
        assert_eq!(WolfEncoding::from_is_utf8(false), WolfEncoding::ShiftJis);
        assert_eq!(WolfEncoding::default(), WolfEncoding::ShiftJis);
    }

    #[test]
    fn decodes_empty_string() {
        for encoding in [WolfEncoding::ShiftJis, WolfEncoding::Utf8] {
            assert_eq!(read(&[0, 0, 0, 0], encoding).unwrap().as_str(), "");
            assert_eq!(read(&prefixed(b""), encoding).unwrap().as_str(), "");
        }
    }

    #[test]
    fn decodes_shift_jis_japanese() {
        let s = read(&prefixed(&MAP_SJIS), WolfEncoding::ShiftJis).unwrap();
        assert_eq!(s.as_str(), "マップ");
        assert_eq!(decode_shift_jis(&MAP_SJIS), "マップ");
    }

    #[test]
    fn encoded_lengths_follow_the_encoding() {
        for (c, sjis, utf8) in [
            ('a', 1, 1),
            ('あ', 2, 3),
            ('ｱ', 1, 3),
            ('é', 2, 2),
            ('😀', 2, 4),
        ] {
            assert_eq!(encoded_len(c, WolfEncoding::ShiftJis), sjis, "{c}");
            assert_eq!(encoded_len(c, WolfEncoding::Utf8), utf8, "{c}");
        }
    }

    #[test]
    fn decodes_utf8_japanese() {
        let s = read(&prefixed(&MAP_UTF8), WolfEncoding::Utf8).unwrap();
        assert_eq!(s.as_str(), "マップ");
        assert_eq!(decode_utf8(&MAP_UTF8), "マップ");
    }

    #[test]
    fn ascii_is_identical_in_both_encodings() {
        let bytes = prefixed(b"Segoe UI");
        assert_eq!(
            read(&bytes, WolfEncoding::ShiftJis).unwrap().as_str(),
            "Segoe UI"
        );
        assert_eq!(
            read(&bytes, WolfEncoding::Utf8).unwrap().as_str(),
            "Segoe UI"
        );
    }

    #[test]
    fn wrong_encoding_does_not_round_trip() {
        // Guards against one encoding silently standing in for the other.
        assert_ne!(
            read(&prefixed(&MAP_UTF8), WolfEncoding::ShiftJis)
                .unwrap()
                .as_str(),
            "マップ"
        );
        assert_ne!(
            read(&prefixed(&MAP_SJIS), WolfEncoding::Utf8)
                .unwrap()
                .as_str(),
            "マップ"
        );
    }

    #[test]
    fn binread_defaults_to_shift_jis() {
        let s = WolfString::read_le(&mut Cursor::new(prefixed(&MAP_SJIS))).unwrap();
        assert_eq!(s.as_str(), "マップ");
    }

    #[test]
    fn truncated_string_is_an_error() {
        let bytes = [0xFFu8, 0xFF, 0xFF, 0xFF, b'a', b'b'];
        for encoding in [WolfEncoding::ShiftJis, WolfEncoding::Utf8] {
            assert!(read(&bytes, encoding).is_err());
        }
        assert!(WolfString::read_le(&mut Cursor::new(bytes)).is_err());
    }
}
