//! `Data/BasicData/Game.dat`: engine configuration and initialization.
//!
//! Layout (little-endian):
//! - `u8` indicator (`0x00` = unencrypted), `b"W\0\0OL\0FM"` magic,
//!   `u8` mode (`0x55` = UTF-8).
//! - `settings_len: u32`, settings bytes (byte 0: base font size, byte 4: FPS).
//! - `string_count: u32`, that many [`WolfString`]s (title, magic string,
//!   decrypt key, font, 3 sub-fonts, default PC graphic, title plus, ...).
//! - Declared file size `u32` (excluding byte 0), unknown `u32`.
//! - `word_count: u32`, that many `u16` words (16: width, 17: height).
//! - Two internal offset `u32`s, the system payload, and the `0xC4` footer.

use std::io::{Cursor, Read, Seek};

use binrw::{BinRead, Endian};

use crate::bounded::read_count;
use crate::error::{ParserError, ParserResult};
use crate::legacy_cipher::deobfuscate;
use crate::protection::strip_notice;
use crate::text::{WolfEncoding, WolfString, read_wolf_bytes};

/// First 8 bytes of the `Game.dat` magic, after the indicator byte.
pub const GAME_DAT_MAGIC_PREFIX: [u8; 8] = [0x57, 0x00, 0x00, 0x4F, 0x4C, 0x00, 0x46, 0x4D];
/// Mode byte value that marks a UTF-8 file (any other value is Shift-JIS).
pub const GAME_DAT_MODE_UTF8: u8 = 0x55;
/// Footer byte of the current format (`0xC4`).
pub const GAME_DAT_FOOTER_BYTE: u8 = 0xC4;
/// Footer bytes of the older formats: `0xC2` (v2.0x), `0xC3` (v2.1x).
pub const GAME_DAT_MIN_FOOTER_BYTE: u8 = 0xC2;

/// Upper bounds on the length fields, rejecting corrupt files before allocating.
const MAX_SETTINGS_LEN: usize = 4096;
const MAX_STRING_COUNT: usize = 1024;
const MAX_WORD_COUNT: usize = 4096;

/// Index of the decrypt key in the string table.
const STR_DECRYPT_KEY: usize = 2;
/// Index of the startup loading background image in the string table.
const STR_LOADING_GRAPHIC: usize = 9;
/// Index of the startup loading progress-bar image in the string table.
const STR_LOADING_GAUGE: usize = 10;

const FILE: &str = "Game.dat";

/// Deserialized `Data/BasicData/Game.dat`: engine settings, title, fonts and resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfGameDat {
    /// True when the file stores its text as UTF-8, false for Shift-JIS.
    pub is_utf8: bool,
    /// Raw settings block; byte 0 is the base font size and byte 4 the frame rate.
    pub settings_bytes: Vec<u8>,
    /// Target frames per second (`settings_bytes[4]`, `60` when absent).
    pub fps: u8,
    /// Base font size in pixels (`settings_bytes[0]`, `16` when absent).
    pub base_font_size: u8,
    /// Tile edge in pixels (`settings_bytes[0]`: 16, 32 or 40).
    pub tile_size: u8,
    /// Game title shown in the window caption.
    pub title: WolfString,
    /// Second string of the table, the engine's magic string.
    pub magic_string: WolfString,
    /// Raw bytes of string 2, without its trailing null. Kept undecoded because
    /// the key is binary data, which text decoding would corrupt.
    pub decrypt_key: Vec<u8>,
    /// Default font name.
    pub font: WolfString,
    /// The three sub-font names.
    pub sub_fonts: [WolfString; 3],
    /// Character sheet used for the player when the game defines none.
    pub default_pc_graphic: WolfString,
    /// Extended title string; `None` when the table has no ninth entry.
    pub title_plus: Option<WolfString>,
    /// Background image shown while the game starts up (`strings[9]`); `None` when the table has
    /// no tenth entry or it is empty.
    pub loading_graphic: Option<WolfString>,
    /// Progress-bar image of the startup loading screen (`strings[10]`); `None` when the table has
    /// no eleventh entry or it is empty.
    pub loading_gauge: Option<WolfString>,
    /// The full string table, including the entries named above.
    pub strings: Vec<WolfString>,
    /// Declared size of the file in bytes, excluding the indicator byte.
    pub file_size: u32,
    /// Second `u32` after the declared size, not decoded.
    pub unknown_size: u32,
    /// The `u16` word table; word 16 is the width and word 17 the height.
    pub words: Vec<u16>,
    /// Game resolution width in pixels.
    pub resolution_width: u32,
    /// Game resolution height in pixels.
    pub resolution_height: u32,
    /// First internal offset `u32`, kept as stored.
    pub int_offset1: u32,
    /// Second internal offset `u32`, kept as stored.
    pub int_offset2: u32,
    /// Engine system data between the offsets and the footer, not yet decoded.
    pub payload: Vec<u8>,
    /// Footer byte as read (`0xC2`, `0xC3` or `0xC4` by version).
    pub footer_byte: u8,
}

impl WolfGameDat {
    /// Parses a `Game.dat` image, removing the legacy obfuscation first when present.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the file is protected, the magic is wrong, a count exceeds its
    /// bound or the data is truncated.
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let bytes = strip_notice(bytes);
        let mut header = [0u8; 10];
        header[1..9].copy_from_slice(&GAME_DAT_MAGIC_PREFIX);
        if let Some(plain) = deobfuscate(bytes, [0, 8, 6], header) {
            return Self::from_reader(&mut Cursor::new(plain));
        }
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    /// Parses a plain `Game.dat` from `reader`, starting at its first byte.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the file is protected, the magic is wrong, a count exceeds its
    /// bound or the data is truncated.
    pub fn from_reader<R: Read + Seek>(reader: &mut R) -> ParserResult<Self> {
        let indicator = u8::read_le(reader)?;
        if indicator != 0 {
            return Err(ParserError::Protected { file: FILE });
        }

        let mut magic = [0u8; 8];
        reader.read_exact(&mut magic)?;
        if magic != GAME_DAT_MAGIC_PREFIX {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: format!("{GAME_DAT_MAGIC_PREFIX:02X?}"),
                found: format!("{magic:02X?}"),
            });
        }
        let is_utf8 = u8::read_le(reader)? == GAME_DAT_MODE_UTF8;

        let settings_len = read_count(reader, FILE, "settings length", MAX_SETTINGS_LEN)?;
        let mut settings_bytes = vec![0u8; settings_len];
        reader.read_exact(&mut settings_bytes)?;

        let base_font_size = settings_bytes.first().copied().unwrap_or(16);
        let tile_size = base_font_size;
        let fps = settings_bytes.get(4).copied().unwrap_or(60);

        let encoding = WolfEncoding::from_is_utf8(is_utf8);
        let string_count = read_count(reader, FILE, "string count", MAX_STRING_COUNT)?;
        let mut strings = Vec::with_capacity(string_count);
        let mut decrypt_key = Vec::new();
        for index in 0..string_count {
            let raw = read_wolf_bytes(reader, Endian::Little)?;
            if index == STR_DECRYPT_KEY {
                decrypt_key = raw.strip_suffix(&[0]).unwrap_or(&raw).to_vec();
            }
            strings.push(WolfString::decode(&raw, encoding));
        }

        let string_at = |i: usize| strings.get(i).cloned().unwrap_or_default();
        let title = string_at(0);
        let magic_string = string_at(1);
        let font = string_at(3);
        let sub_fonts = [string_at(4), string_at(5), string_at(6)];
        let default_pc_graphic = string_at(7);
        let title_plus = strings.get(8).cloned();
        let non_empty_string =
            |i: usize| strings.get(i).filter(|s| !s.as_str().is_empty()).cloned();
        let loading_graphic = non_empty_string(STR_LOADING_GRAPHIC);
        let loading_gauge = non_empty_string(STR_LOADING_GAUGE);

        let file_size = u32::read_le(reader)?;
        let unknown_size = u32::read_le(reader)?;

        let word_count = read_count(reader, FILE, "word count", MAX_WORD_COUNT)?;
        let words = (0..word_count)
            .map(|_| u16::read_le(reader))
            .collect::<Result<Vec<_>, _>>()?;

        // v2.0x files carry no resolution words: Game.exe derives the screen
        // from the tile size.
        let (default_width, default_height) = match tile_size {
            32 => (640, 480),
            40 => (800, 600),
            _ => (320, 240),
        };
        let resolution_width = words.get(16).map_or(default_width, |&w| u32::from(w));
        let resolution_height = words.get(17).map_or(default_height, |&w| u32::from(w));

        let int_offset1 = u32::read_le(reader)?;
        let int_offset2 = u32::read_le(reader)?;

        let mut payload = Vec::new();
        reader.read_to_end(&mut payload)?;
        let Some(footer_byte) = payload.pop() else {
            return Err(ParserError::CorruptedData {
                file: FILE,
                details: "Missing footer byte (unexpected EOF)".into(),
            });
        };
        if !(GAME_DAT_MIN_FOOTER_BYTE..=GAME_DAT_FOOTER_BYTE).contains(&footer_byte) {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: format!("{GAME_DAT_MIN_FOOTER_BYTE:#04X}..={GAME_DAT_FOOTER_BYTE:#04X}"),
                found: format!("{footer_byte:#04X}"),
            });
        }

        Ok(Self {
            is_utf8,
            settings_bytes,
            fps,
            base_font_size,
            tile_size,
            title,
            magic_string,
            decrypt_key,
            font,
            sub_fonts,
            default_pc_graphic,
            title_plus,
            loading_graphic,
            loading_gauge,
            strings,
            file_size,
            unknown_size,
            words,
            resolution_width,
            resolution_height,
            int_offset1,
            int_offset2,
            payload,
            footer_byte,
        })
    }
}

/// A synthetic UTF-8 `Game.dat` for tests whose window title is `title` (`strings[0]`) and
/// whose title suffix is `title_plus` (`strings[8]`); the other fields hold stand-ins. Enabled by
/// the `test-support` feature; no game data is involved.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn game_dat_with_titles(title: &str, title_plus: &str) -> Vec<u8> {
    synthetic_game_dat(title, title_plus, 5, true, GAME_DAT_FOOTER_BYTE)
}

/// Like [`game_dat_with_titles`] for a game of another engine era: a `Game.dat` with
/// `settings_len` settings bytes (the length the editor generations differ by), the text
/// encoding of `utf8` and the given `footer` byte.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn game_dat_with_era(settings_len: usize, utf8: bool, footer: u8) -> Vec<u8> {
    synthetic_game_dat("Era", "", settings_len, utf8, footer)
}

#[cfg(any(test, feature = "test-support"))]
fn synthetic_game_dat(
    title: &str,
    title_plus: &str,
    settings_len: usize,
    utf8: bool,
    footer: u8,
) -> Vec<u8> {
    fn wolf_str(text: &str) -> Vec<u8> {
        let mut raw = text.as_bytes().to_vec();
        raw.push(0);
        let mut out = u32::try_from(raw.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes()
            .to_vec();
        out.extend(raw);
        out
    }
    let mut b = vec![0x00];
    b.extend_from_slice(&GAME_DAT_MAGIC_PREFIX);
    b.push(if utf8 { GAME_DAT_MODE_UTF8 } else { 0 });
    b.extend(
        u32::try_from(settings_len)
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    // Tile size 16, fps 60 in the first five bytes; zeros after them.
    let mut settings = vec![0u8; settings_len];
    for (slot, value) in settings.iter_mut().zip([16, 0, 0, 0, 60]) {
        *slot = value;
    }
    b.extend(settings);
    let strings = [title, "", "key", "Font", "", "", "", "", title_plus];
    b.extend(
        u32::try_from(strings.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for text in strings {
        b.extend(wolf_str(text));
    }
    b.extend(0u32.to_le_bytes()); // file size
    b.extend(0u32.to_le_bytes()); // unknown
    b.extend(16u32.to_le_bytes());
    b.extend([0; 32]); // sixteen words
    b.extend(0u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.push(footer);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn u32le(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }

    fn wolf_str(bytes: &[u8]) -> Vec<u8> {
        let mut out = u32le(u32::try_from(bytes.len()).unwrap()).to_vec();
        out.extend_from_slice(bytes);
        out
    }

    /// A minimal valid UTF-8 Game.dat: 5 settings bytes, 4 strings, 18 words,
    /// 3 payload bytes.
    fn minimal_game_dat() -> Vec<u8> {
        game_dat(GAME_DAT_MODE_UTF8, b"Title\0")
    }

    /// [`minimal_game_dat`] with the given mode byte and raw title bytes.
    fn game_dat(mode: u8, title: &[u8]) -> Vec<u8> {
        let mut b = vec![0x00];
        b.extend_from_slice(&GAME_DAT_MAGIC_PREFIX);
        b.push(mode);
        b.extend(u32le(5));
        b.extend([12, 0, 0, 0, 30]); // font size 12, fps 30
        b.extend(u32le(4));
        b.extend(wolf_str(title));
        b.extend(wolf_str(b"\0"));
        b.extend(wolf_str(&[0xFF, 0x80, 0x00])); // binary decrypt key
        b.extend(wolf_str(b"Font\0"));
        b.extend(u32le(1234)); // file size
        b.extend(u32le(0)); // unknown
        b.extend(u32le(18));
        for i in 0..16u16 {
            b.extend(i.to_le_bytes());
        }
        b.extend(640u16.to_le_bytes());
        b.extend(480u16.to_le_bytes());
        b.extend(u32le(11));
        b.extend(u32le(22));
        b.extend([0xAA, 0xBB, 0xCC]);
        b.push(GAME_DAT_FOOTER_BYTE);
        b
    }

    /// A UTF-8 Game.dat whose string table is exactly `strings`.
    fn game_dat_with_strings(strings: &[&str]) -> Vec<u8> {
        let mut b = vec![0x00];
        b.extend_from_slice(&GAME_DAT_MAGIC_PREFIX);
        b.push(GAME_DAT_MODE_UTF8);
        b.extend(u32le(5));
        b.extend([12, 0, 0, 0, 30]);
        b.extend(u32le(u32::try_from(strings.len()).unwrap()));
        for text in strings {
            let mut raw = text.as_bytes().to_vec();
            raw.push(0);
            b.extend(wolf_str(&raw));
        }
        b.extend(u32le(1234));
        b.extend(u32le(0));
        b.extend(u32le(18));
        for i in 0..18u16 {
            b.extend(i.to_le_bytes());
        }
        b.extend(u32le(11));
        b.extend(u32le(22));
        b.push(GAME_DAT_FOOTER_BYTE);
        b
    }

    #[test]
    fn startup_loading_graphic_and_gauge_come_from_strings_9_and_10() {
        let mut strings = vec!["Title", "", "key", "Font", "", "", "", "", ""];
        strings.push("Picture/Loading.png");
        strings.push("Picture/Gauge.png");
        strings.push("<GUAGE> <SOFT>");
        let game = WolfGameDat::from_bytes(&game_dat_with_strings(&strings)).unwrap();
        assert_eq!(
            game.loading_graphic.as_ref().map(WolfString::as_str),
            Some("Picture/Loading.png")
        );
        assert_eq!(
            game.loading_gauge.as_ref().map(WolfString::as_str),
            Some("Picture/Gauge.png")
        );
    }

    #[test]
    fn startup_loading_fields_are_none_when_absent_or_empty() {
        // No tenth entry at all.
        let game = WolfGameDat::from_bytes(&minimal_game_dat()).unwrap();
        assert_eq!((game.loading_graphic, game.loading_gauge), (None, None));
        // Entries present but empty.
        let strings = vec!["Title", "", "key", "Font", "", "", "", "", "", "", "", ""];
        let game = WolfGameDat::from_bytes(&game_dat_with_strings(&strings)).unwrap();
        assert_eq!((game.loading_graphic, game.loading_gauge), (None, None));
    }

    #[test]
    fn the_synthetic_builders_parse_back_to_what_they_were_given() {
        // Other crates' tests build their Game.dat with these; each must read back.
        let game = WolfGameDat::from_bytes(&game_dat_with_titles("My Game", " Plus")).unwrap();
        assert!(game.is_utf8);
        assert_eq!(game.title.as_str(), "My Game");
        assert_eq!(
            game.title_plus.as_ref().map(WolfString::as_str),
            Some(" Plus")
        );
        assert_eq!((game.tile_size, game.fps), (16, 60));
        assert_eq!(game.footer_byte, GAME_DAT_FOOTER_BYTE);
        for (settings_len, utf8, footer) in [
            (5, false, GAME_DAT_MIN_FOOTER_BYTE),
            (12, true, GAME_DAT_FOOTER_BYTE),
        ] {
            let game = WolfGameDat::from_bytes(&game_dat_with_era(settings_len, utf8, footer))
                .unwrap_or_else(|e| panic!("{settings_len} settings bytes: {e}"));
            assert_eq!(game.settings_bytes.len(), settings_len);
            assert_eq!(game.is_utf8, utf8);
            assert_eq!(game.footer_byte, footer);
            assert_eq!(game.title.as_str(), "Era");
        }
    }

    #[test]
    fn parses_minimal_game_dat() {
        let game = WolfGameDat::from_bytes(&minimal_game_dat()).unwrap();
        assert!(game.is_utf8);
        assert_eq!(game.base_font_size, 12);
        assert_eq!(game.fps, 30);
        assert_eq!(game.title.as_str(), "Title");
        assert_eq!(game.font.as_str(), "Font");
        assert_eq!(game.decrypt_key, vec![0xFF, 0x80]);
        assert_eq!(game.title_plus, None);
        assert_eq!(game.file_size, 1234);
        assert_eq!((game.resolution_width, game.resolution_height), (640, 480));
        assert_eq!((game.int_offset1, game.int_offset2), (11, 22));
        assert_eq!(game.payload, vec![0xAA, 0xBB, 0xCC]);
    }

    /// [`minimal_game_dat`] as a v2.0x file: tile size `tile`, no resolution
    /// words, footer `0xC2`.
    fn v2_game_dat(tile: u8) -> Vec<u8> {
        let mut b = minimal_game_dat();
        b[14] = tile; // settings byte 0
        // Word count 18 -> 16: drop the two resolution words.
        let words_at = 14 + 5 + 4 + (4 + 6) + (4 + 1) + (4 + 3) + (4 + 5) + 4 + 4;
        b[words_at..words_at + 4].copy_from_slice(&u32le(16));
        b.drain(words_at + 4 + 32..words_at + 4 + 36);
        *b.last_mut().unwrap() = GAME_DAT_MIN_FOOTER_BYTE;
        b
    }

    #[test]
    fn v2_resolution_follows_the_tile_size() {
        for (tile, size) in [(32, (640, 480)), (40, (800, 600)), (16, (320, 240))] {
            let game = WolfGameDat::from_bytes(&v2_game_dat(tile)).unwrap();
            assert_eq!(game.tile_size, tile);
            assert_eq!(game.words.len(), 16);
            assert_eq!((game.resolution_width, game.resolution_height), size);
            assert_eq!(game.footer_byte, GAME_DAT_MIN_FOOTER_BYTE);
        }
    }

    #[test]
    fn accepts_the_intermediate_footer_and_keeps_explicit_resolution() {
        let mut bytes = minimal_game_dat();
        *bytes.last_mut().unwrap() = 0xC3;
        let game = WolfGameDat::from_bytes(&bytes).unwrap();
        assert_eq!((game.resolution_width, game.resolution_height), (640, 480));
        assert_eq!(game.tile_size, 12);
    }

    #[test]
    fn decodes_strings_with_the_file_encoding() {
        let utf8 = WolfGameDat::from_bytes(&game_dat(GAME_DAT_MODE_UTF8, "マップ\0".as_bytes()));
        assert_eq!(utf8.unwrap().title.as_str(), "マップ");

        let sjis = [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76, 0x00]; // "マップ" in Shift-JIS
        let game = WolfGameDat::from_bytes(&game_dat(0x00, &sjis)).unwrap();
        assert!(!game.is_utf8);
        assert_eq!(game.title.as_str(), "マップ");
    }

    #[test]
    fn rejects_encrypted_indicator() {
        let mut bytes = minimal_game_dat();
        bytes[0] = 0x01;
        assert!(matches!(
            WolfGameDat::from_bytes(&bytes),
            Err(ParserError::Protected { .. })
        ));
    }

    #[test]
    fn rejects_bad_magic_prefix() {
        let mut bytes = minimal_game_dat();
        bytes[1] = b'X';
        assert!(matches!(
            WolfGameDat::from_bytes(&bytes),
            Err(ParserError::InvalidMagic { .. })
        ));
    }

    #[test]
    fn rejects_missing_footer() {
        let mut bytes = minimal_game_dat();
        bytes.truncate(bytes.len() - 4); // drop payload and footer, keep the offsets
        assert!(matches!(
            WolfGameDat::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }

    #[test]
    fn rejects_wrong_footer_byte() {
        let mut bytes = minimal_game_dat();
        *bytes.last_mut().unwrap() = 0x00;
        assert!(matches!(
            WolfGameDat::from_bytes(&bytes),
            Err(ParserError::InvalidMagic { .. })
        ));
    }

    #[test]
    fn rejects_truncated_input() {
        let bytes = minimal_game_dat();
        // Cut inside the string table: the font string's length prefix promises
        // more bytes than remain.
        assert!(WolfGameDat::from_bytes(&bytes[..50]).is_err());
        assert!(WolfGameDat::from_bytes(&[]).is_err());
    }

    #[test]
    fn rejects_excessive_string_count() {
        let mut bytes = minimal_game_dat();
        bytes[19..23].copy_from_slice(&u32le(u32::MAX));
        assert!(matches!(
            WolfGameDat::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }
}
