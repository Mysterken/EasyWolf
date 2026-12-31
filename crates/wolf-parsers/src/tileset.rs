//! `Data/BasicData/TileSetData.dat`: tileset graphics, tags and passability.
//!
//! Layout (little-endian): `u8` indicator (`0x00` = unencrypted),
//! `b"W\0\0OL?FM\0"` magic (byte 5 is `0x55` for UTF-8), `u8` version,
//! `tileset_count: u32`, then per tileset: name, base graphic, 31 autotile
//! graphics (15 before version 210), `0xFF`, tag numbers (`u32` count + bytes),
//! `0xFF`, passability flags (`u32` count + `u32`s). The file ends with `0xCF`.

use std::io::{Cursor, Read, Seek};

use binrw::{BinRead, Endian};

use crate::bounded::read_count;
use crate::error::{ParserError, ParserResult};
use crate::legacy_cipher::{deobfuscate, plain_header};
use crate::protection::strip_notice;
use crate::text::{WolfEncoding, WolfString};

/// Mode byte value that marks a UTF-8 file (any other value is Shift-JIS).
pub const TILESET_MODE_UTF8_BYTE: u8 = 0x55;
/// Separator byte before the tag and passability lists (`0xFF`).
pub const TILESET_SEPARATOR_BYTE: u8 = 0xFF;
/// Footer byte of the file (`0xCF`).
pub const TILESET_FOOTER_BYTE: u8 = 0xCF;

/// Autotile graphics per tileset from version 210 on.
pub const AUTOTILE_COUNT_V210: usize = 31;
/// Autotile graphics per tileset before version 210.
pub const AUTOTILE_COUNT_V209: usize = 15;

/// First version (`0xD2`) storing [`AUTOTILE_COUNT_V210`] autotiles.
const VERSION_V210: u8 = 210;

const TILESET_FILE: &str = "TileSetData.dat";
/// Magic with the mode byte (index 5) zeroed.
const TILESET_MAGIC: [u8; 9] = *b"W\0\0OL\0FM\0";
const TILESET_MAGIC_MODE_INDEX: usize = 5;

/// Upper bounds on the length fields, rejecting corrupt files before allocating.
const MAX_TILESETS: usize = 256;
const MAX_TAG_COUNT: usize = 65536;
const MAX_PASSABLE_COUNT: usize = 65536;

/// Passability bitmask constants. The low 4 bits block movement in one direction
/// each (1 = blocked); the rest are tile attributes.
pub mod passability {
    /// Movement downward is blocked.
    pub const DOWN_BLOCKED: u32 = 0x01;
    /// Movement left is blocked.
    pub const LEFT_BLOCKED: u32 = 0x02;
    /// Movement right is blocked.
    pub const RIGHT_BLOCKED: u32 = 0x04;
    /// Movement upward is blocked.
    pub const UP_BLOCKED: u32 = 0x08;
    /// Mask of the four direction bits: blocked every way.
    pub const ALL_BLOCKED: u32 = 0x0F;

    /// Drawn above characters (the editor's star attribute).
    pub const STAR_ABOVE: u32 = 0x10;
    /// Quarter-tile attribute bit (`0x20`), kept as stored.
    pub const QUARTER_TILE: u32 = 0x20;
    /// The editor's □: a character standing on it, with no height off the
    /// ground, is half a tile semi-transparent at the feet.
    pub const SQUARE: u32 = 0x40;
    /// The player can talk to events across this tile.
    pub const COUNTER: u32 = 0x80;
    /// Drawn above characters standing on or behind it (the editor's ▲).
    /// The sample tileset sets it on tree canopies and pillar shafts, which
    /// sit above an impassable base chip.
    pub const TRIANGLE_ABOVE: u32 = 0x100;
    /// Passability taken from the layer below (the editor's "Match Layer
    /// Below"): windows and wall decorations over walls. Never set with a
    /// blocking bit in the Sample Game tilesets.
    pub const MATCH_LAYER_BELOW: u32 = 0x200;
    /// The editor's down-arrow attribute bit (`0x4000`), kept as stored.
    pub const DOWN_ARROW: u32 = 0x4000;
    /// The editor's bush-triangle attribute bit (`0x8000`), kept as stored.
    pub const BUSH_TRIANGLE: u32 = 0x8000;
}

/// A single tileset definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfTileSet {
    /// Tileset name.
    pub name: WolfString,
    /// Base tileset graphic file (the tile chips).
    pub base_tileset_file: WolfString,
    /// Autotile graphic files, 31 from version 210 on and 15 before.
    pub auto_tile_files: Vec<WolfString>,
    /// One tag number per tile, indexed by tile ID.
    pub tag_numbers: Vec<u8>,
    /// One [`passability`] bitmask per tile, indexed by tile ID.
    pub passability_flags: Vec<u32>,
    /// Not in the file: whoever runs the game sets it for a game whose player is stopped by no
    /// tile past the end of this set ([`Self::flags_of`]).
    pub past_end_passes: bool,
}

/// What [`WolfTileSet::flags_of`] answers past the end of a set whose player is not stopped
/// there: nothing of its own, the layer below decides.
pub const PAST_END_FLAGS: u32 = passability::MATCH_LAYER_BELOW;

/// Passability and attribute queries by tile index. A tile index beyond the
/// tileset's flags counts as blocked in every direction with no attributes, unless
/// [`WolfTileSet::past_end_passes`].
impl WolfTileSet {
    /// The flags of the tile, [`PAST_END_FLAGS`] past the end of a set that passes; `None`
    /// for a tile that blocks because the set does not list it.
    pub fn flags_of(&self, tile_id: usize) -> Option<u32> {
        self.passability_flags
            .get(tile_id)
            .copied()
            .or(self.past_end_passes.then_some(PAST_END_FLAGS))
    }

    /// Returns whether the tile can be entered moving down.
    pub fn is_passable_down(&self, tile_id: usize) -> bool {
        self.is_open(tile_id, passability::DOWN_BLOCKED)
    }

    /// Returns whether the tile can be entered moving left.
    pub fn is_passable_left(&self, tile_id: usize) -> bool {
        self.is_open(tile_id, passability::LEFT_BLOCKED)
    }

    /// Returns whether the tile can be entered moving right.
    pub fn is_passable_right(&self, tile_id: usize) -> bool {
        self.is_open(tile_id, passability::RIGHT_BLOCKED)
    }

    /// Returns whether the tile can be entered moving up.
    pub fn is_passable_up(&self, tile_id: usize) -> bool {
        self.is_open(tile_id, passability::UP_BLOCKED)
    }

    /// Returns whether the tile carries the star attribute (drawn above characters).
    pub fn is_star_above(&self, tile_id: usize) -> bool {
        self.has_attribute(tile_id, passability::STAR_ABOVE)
    }

    /// True if the tile is drawn over characters: a star (★) or triangle (▲) tile.
    pub fn is_drawn_above_characters(&self, tile_id: usize) -> bool {
        self.has_attribute(
            tile_id,
            passability::STAR_ABOVE | passability::TRIANGLE_ABOVE,
        )
    }

    /// True if the tile is a triangle (▲) without a star: a chip that hides
    /// the characters standing on its row or behind it, but not those in
    /// front. A tile with both attributes is a star, which wins
    /// ("▲より★が優先されます").
    pub fn is_triangle_above(&self, tile_id: usize) -> bool {
        self.has_attribute(tile_id, passability::TRIANGLE_ABOVE)
            && !self.has_attribute(tile_id, passability::STAR_ABOVE)
    }

    /// True if any tile of the set is a star (★).
    pub fn has_star_tiles(&self) -> bool {
        self.passability_flags
            .iter()
            .any(|&flags| flags & passability::STAR_ABOVE != 0)
    }

    /// True if any tile of the set is a triangle (▲) without a star
    /// ([`Self::is_triangle_above`]).
    pub fn has_triangle_tiles(&self) -> bool {
        self.passability_flags.iter().any(|&flags| {
            flags & passability::TRIANGLE_ABOVE != 0 && flags & passability::STAR_ABOVE == 0
        })
    }

    /// True if the tile takes its passability from the layer below.
    pub fn matches_layer_below(&self, tile_id: usize) -> bool {
        self.has_attribute(tile_id, passability::MATCH_LAYER_BELOW)
    }

    /// Returns whether the tile is a counter (events behind it can be talked to).
    pub fn is_counter(&self, tile_id: usize) -> bool {
        self.has_attribute(tile_id, passability::COUNTER)
    }

    /// True if the tile is a square (□): a character standing on it is half
    /// submerged ([`passability::SQUARE`]).
    pub fn is_square(&self, tile_id: usize) -> bool {
        self.has_attribute(tile_id, passability::SQUARE)
    }

    /// Returns the tile's tag number, or `None` when the tile is out of range.
    pub fn tag_number(&self, tile_id: usize) -> Option<u8> {
        self.tag_numbers.get(tile_id).copied()
    }

    /// True if the tile exists and none of the `blocked` bits are set. A
    /// quarter tile ([`passability::QUARTER_TILE`]) is read by whole-tile
    /// movement as a whole: any of its four quarter bits closes every edge
    /// (Game.exe's whole-step test), and with none set it is open.
    fn is_open(&self, tile_id: usize, blocked: u32) -> bool {
        self.flags_of(tile_id).is_some_and(|flags| {
            if flags & passability::QUARTER_TILE != 0 {
                flags & passability::ALL_BLOCKED == 0
            } else {
                flags & blocked == 0
            }
        })
    }

    /// True if the tile exists and has any of the `attribute` bits set.
    fn has_attribute(&self, tile_id: usize, attribute: u32) -> bool {
        self.passability_flags
            .get(tile_id)
            .is_some_and(|&flags| flags & attribute != 0)
    }
}

/// Deserialized `TileSetData.dat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfTileSetData {
    /// True when the file stores its text as UTF-8, false for Shift-JIS.
    pub is_utf8: bool,
    /// Version byte (`210` and later store 31 autotiles).
    pub version: u8,
    /// The tilesets, in file order.
    pub tilesets: Vec<WolfTileSet>,
}

impl WolfTileSetData {
    /// Parses a `TileSetData.dat` image, removing the legacy obfuscation first when present.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the file is protected, the magic or a marker byte is wrong, a
    /// count exceeds its bound or the data is truncated.
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let bytes = strip_notice(bytes);
        if let Some(plain) = deobfuscate(bytes, [0, 3, 9], plain_header(TILESET_MAGIC)) {
            return Self::from_reader(&mut Cursor::new(plain));
        }
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    /// Parses a plain `TileSetData.dat` from `reader`, starting at its first byte.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the file is protected, the magic or a marker byte is wrong, a
    /// count exceeds its bound or the data is truncated.
    pub fn from_reader<R: Read + Seek>(reader: &mut R) -> ParserResult<Self> {
        let indicator = u8::read_le(reader)?;
        if indicator != 0 {
            return Err(ParserError::Protected { file: TILESET_FILE });
        }

        let mut magic = [0u8; 9];
        reader.read_exact(&mut magic)?;
        let mode = magic[TILESET_MAGIC_MODE_INDEX];
        let mut masked = magic;
        masked[TILESET_MAGIC_MODE_INDEX] = 0;
        if masked != TILESET_MAGIC {
            return Err(ParserError::InvalidMagic {
                file: TILESET_FILE,
                expected: "W\\0\\0OL[U/\\0]FM\\0".into(),
                found: format!("{magic:02X?}"),
            });
        }
        let is_utf8 = mode == TILESET_MODE_UTF8_BYTE;
        let encoding = WolfEncoding::from_is_utf8(is_utf8);

        let version = u8::read_le(reader)?;
        let autotile_count = if version >= VERSION_V210 {
            AUTOTILE_COUNT_V210
        } else {
            AUTOTILE_COUNT_V209
        };

        let tileset_count = read_count(reader, TILESET_FILE, "tileset count", MAX_TILESETS)?;
        let mut tilesets = Vec::with_capacity(tileset_count);
        for _ in 0..tileset_count {
            let name = read_str(reader, encoding)?;
            let base_tileset_file = read_str(reader, encoding)?;
            let auto_tile_files = (0..autotile_count)
                .map(|_| read_str(reader, encoding))
                .collect::<ParserResult<Vec<_>>>()?;

            expect_separator(reader)?;
            let tag_count = read_count(reader, TILESET_FILE, "tag number count", MAX_TAG_COUNT)?;
            let mut tag_numbers = vec![0u8; tag_count];
            reader.read_exact(&mut tag_numbers)?;

            expect_separator(reader)?;
            let pass_count = read_count(
                reader,
                TILESET_FILE,
                "tile passable count",
                MAX_PASSABLE_COUNT,
            )?;
            let passability_flags = (0..pass_count)
                .map(|_| u32::read_le(reader))
                .collect::<Result<Vec<_>, _>>()?;

            tilesets.push(WolfTileSet {
                name,
                base_tileset_file,
                auto_tile_files,
                tag_numbers,
                passability_flags,
                past_end_passes: false,
            });
        }

        let footer = u8::read_le(reader)?;
        if footer != TILESET_FOOTER_BYTE {
            return Err(ParserError::InvalidMagic {
                file: TILESET_FILE,
                expected: format!("{TILESET_FOOTER_BYTE:#04X}"),
                found: format!("{footer:#04X}"),
            });
        }

        Ok(Self {
            is_utf8,
            version,
            tilesets,
        })
    }
}

fn read_str<R: Read + Seek>(reader: &mut R, encoding: WolfEncoding) -> ParserResult<WolfString> {
    Ok(WolfString::read_with_encoding(
        reader,
        Endian::Little,
        encoding,
    )?)
}

fn expect_separator<R: Read + Seek>(reader: &mut R) -> ParserResult<()> {
    let separator = u8::read_le(reader)?;
    if separator != TILESET_SEPARATOR_BYTE {
        return Err(ParserError::InvalidMagic {
            file: TILESET_FILE,
            expected: format!("{TILESET_SEPARATOR_BYTE:#04X}"),
            found: format!("{separator:#04X}"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// "マップ" in Shift-JIS.
    const MAP_SJIS: [u8; 6] = [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76];

    const TAGS: [u8; 5] = [0, 1, 2, 3, 4];
    const FLAGS: [u32; 5] = [
        passability::ALL_BLOCKED,
        0x00,
        passability::STAR_ABOVE,
        passability::COUNTER,
        passability::DOWN_BLOCKED | passability::RIGHT_BLOCKED,
    ];

    fn u32le(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }

    fn wolf_str(bytes: &[u8]) -> Vec<u8> {
        let mut out = u32le(u32::try_from(bytes.len() + 1).unwrap()).to_vec();
        out.extend_from_slice(bytes);
        out.push(0);
        out
    }

    /// One tileset named `name`, with `autotiles` autotile entries, [`TAGS`] and [`FLAGS`].
    fn tileset_data(mode: u8, version: u8, name: &[u8], autotiles: usize) -> Vec<u8> {
        let mut b = vec![0x00];
        let mut magic = TILESET_MAGIC;
        magic[TILESET_MAGIC_MODE_INDEX] = mode;
        b.extend(magic);
        b.push(version);
        b.extend(u32le(1));
        b.extend(wolf_str(name));
        b.extend(wolf_str(b"MapChip/base.png"));
        for i in 0..autotiles {
            b.extend(wolf_str(format!("auto{i}.png").as_bytes()));
        }
        b.push(TILESET_SEPARATOR_BYTE);
        b.extend(u32le(5));
        b.extend(TAGS);
        b.push(TILESET_SEPARATOR_BYTE);
        b.extend(u32le(5));
        for flags in FLAGS {
            b.extend(u32le(flags));
        }
        b.push(TILESET_FOOTER_BYTE);
        b
    }

    fn utf8_v211() -> Vec<u8> {
        tileset_data(TILESET_MODE_UTF8_BYTE, 211, "マップ".as_bytes(), 31)
    }

    /// Offset of the first separator in [`utf8_v211`].
    fn separator1_offset() -> usize {
        let header = 1 + 9 + 1 + 4;
        let strings = wolf_str("マップ".as_bytes()).len()
            + wolf_str(b"MapChip/base.png").len()
            + (0..31)
                .map(|i| wolf_str(format!("auto{i}.png").as_bytes()).len())
                .sum::<usize>();
        header + strings
    }

    fn assert_invalid_magic(bytes: &[u8]) {
        let result = WolfTileSetData::from_bytes(bytes);
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn square_tiles_carry_attribute_0x40_and_nothing_else_does() {
        let flags = [
            0,
            passability::SQUARE,
            passability::SQUARE | passability::COUNTER,
            passability::DOWN_ARROW,
            passability::QUARTER_TILE,
        ];
        let set = WolfTileSet {
            name: WolfString::new("square"),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: vec![0; flags.len()],
            passability_flags: flags.to_vec(),
            past_end_passes: false,
        };
        let squares: Vec<bool> = (0..6).map(|tile| set.is_square(tile)).collect();
        // The tile past the flags is no square.
        assert_eq!(squares, [false, true, true, false, false, false]);
    }

    #[test]
    fn star_and_triangle_tiles_are_found_in_the_set() {
        let with = |flags: &[u32]| WolfTileSet {
            name: WolfString::new("set"),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: vec![0; flags.len()],
            passability_flags: flags.to_vec(),
            past_end_passes: false,
        };
        let plain = with(&[0, passability::SQUARE, passability::COUNTER]);
        assert!(!plain.has_star_tiles() && !plain.has_triangle_tiles());
        assert!(!with(&[]).has_star_tiles() && !with(&[]).has_triangle_tiles());
        let star = with(&[0, passability::STAR_ABOVE]);
        assert!(star.has_star_tiles() && !star.has_triangle_tiles());
        let triangle = with(&[passability::TRIANGLE_ABOVE]);
        assert!(!triangle.has_star_tiles() && triangle.has_triangle_tiles());
        // A tile with both is a star, which wins.
        let both = with(&[passability::STAR_ABOVE | passability::TRIANGLE_ABOVE]);
        assert!(both.has_star_tiles() && !both.has_triangle_tiles());
    }

    #[test]
    fn parses_utf8_v211() {
        let data = WolfTileSetData::from_bytes(&utf8_v211()).unwrap();
        assert!(data.is_utf8);
        assert_eq!(data.version, 211);
        let tileset = &data.tilesets[0];
        assert_eq!(tileset.name.as_str(), "マップ");
        assert_eq!(tileset.base_tileset_file.as_str(), "MapChip/base.png");
        assert_eq!(tileset.auto_tile_files.len(), AUTOTILE_COUNT_V210);
        assert_eq!(tileset.auto_tile_files[30].as_str(), "auto30.png");
        assert_eq!(tileset.tag_numbers, TAGS.to_vec());
        assert_eq!(tileset.passability_flags, FLAGS.to_vec());
    }

    #[test]
    fn parses_shift_jis_v209_with_15_autotiles() {
        let bytes = tileset_data(0x00, 209, &MAP_SJIS, 15);
        let data = WolfTileSetData::from_bytes(&bytes).unwrap();
        assert!(!data.is_utf8);
        let tileset = &data.tilesets[0];
        assert_eq!(tileset.name.as_str(), "マップ");
        assert_eq!(tileset.auto_tile_files.len(), AUTOTILE_COUNT_V209);
        assert_eq!(tileset.passability_flags, FLAGS.to_vec());
    }

    #[test]
    fn autotile_count_follows_version_not_mode() {
        // A v210 Shift-JIS file still has 31 autotiles.
        let bytes = tileset_data(0x00, 210, &MAP_SJIS, 31);
        let data = WolfTileSetData::from_bytes(&bytes).unwrap();
        assert_eq!(data.tilesets[0].auto_tile_files.len(), AUTOTILE_COUNT_V210);
        // A v209 layout misread as v210 runs into the separator and fails.
        assert!(WolfTileSetData::from_bytes(&tileset_data(0x00, 210, &MAP_SJIS, 15)).is_err());
    }

    #[test]
    fn rejects_encrypted_indicator() {
        let mut bytes = utf8_v211();
        bytes[0] = 0x01;
        assert!(matches!(
            WolfTileSetData::from_bytes(&bytes),
            Err(ParserError::Protected { .. })
        ));
    }

    #[test]
    fn rejects_invalid_magic() {
        let mut bytes = utf8_v211();
        bytes[1] = b'X';
        assert_invalid_magic(&bytes);
    }

    #[test]
    fn rejects_invalid_separators() {
        let sep1 = separator1_offset();
        let mut bytes = utf8_v211();
        assert_eq!(bytes[sep1], TILESET_SEPARATOR_BYTE);
        bytes[sep1] = 0x00;
        assert_invalid_magic(&bytes);

        let sep2 = sep1 + 1 + 4 + TAGS.len();
        let mut bytes = utf8_v211();
        assert_eq!(bytes[sep2], TILESET_SEPARATOR_BYTE);
        bytes[sep2] = 0xFE;
        assert_invalid_magic(&bytes);
    }

    #[test]
    fn rejects_invalid_footer() {
        let mut bytes = utf8_v211();
        *bytes.last_mut().unwrap() = 0x00;
        assert_invalid_magic(&bytes);
    }

    #[test]
    fn rejects_excessive_counts() {
        let mut bytes = utf8_v211();
        bytes[11..15].copy_from_slice(&u32le(u32::MAX));
        assert!(matches!(
            WolfTileSetData::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }

    #[test]
    fn rejects_truncated_input() {
        let bytes = utf8_v211();
        let sep1 = separator1_offset();
        // Header, tileset count, a string, separator 1, tags, separator 2, flags, footer.
        for len in [
            0,
            5,
            11,
            13,
            20,
            sep1,
            sep1 + 3,
            sep1 + 6,
            sep1 + 10,
            bytes.len() - 1,
        ] {
            assert!(
                WolfTileSetData::from_bytes(&bytes[..len]).is_err(),
                "length {len} parsed"
            );
        }
    }

    #[test]
    fn evaluates_passability_bitmasks() {
        let data = WolfTileSetData::from_bytes(&utf8_v211()).unwrap();
        let t = &data.tilesets[0];
        let dirs = |id| {
            [
                t.is_passable_down(id),
                t.is_passable_left(id),
                t.is_passable_right(id),
                t.is_passable_up(id),
            ]
        };

        // 0x0F: wall.
        assert_eq!(dirs(0), [false; 4]);
        assert!(!t.is_star_above(0) && !t.is_counter(0));
        // 0x00: floor.
        assert_eq!(dirs(1), [true; 4]);
        assert!(!t.is_star_above(1) && !t.is_counter(1));
        // 0x10: star, passable.
        assert_eq!(dirs(2), [true; 4]);
        assert!(t.is_star_above(2) && !t.is_counter(2));
        // 0x80: counter, passable.
        assert_eq!(dirs(3), [true; 4]);
        assert!(t.is_counter(3) && !t.is_star_above(3));
        // 0x05: down and right blocked only.
        assert_eq!(dirs(4), [false, true, false, true]);

        // Out of range: blocked, no attributes, no tag.
        assert_eq!(dirs(5), [false; 4]);
        assert!(!t.is_star_above(5) && !t.is_counter(5));
        assert_eq!(t.tag_number(4), Some(4));
        assert_eq!(t.tag_number(5), None);
    }

    #[test]
    fn a_quarter_tile_with_any_quarter_blocked_is_closed_on_every_edge() {
        // 0x2A: quarter-tile attribute with the top-left and bottom-left
        // quarters blocked (a fence). Whole-tile movement refuses it from
        // every side, not only the left edge. 0x20: quarter attribute with no
        // quarter blocked stays open. 0x01 without the attribute still
        // blocks the down edge alone.
        let t = WolfTileSet {
            name: WolfString::default(),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: Vec::new(),
            passability_flags: vec![0x002A, 0x0020, 0x0001, 0x0022 | 0x0004],
            past_end_passes: false,
        };
        let dirs = |id| {
            [
                t.is_passable_down(id),
                t.is_passable_left(id),
                t.is_passable_right(id),
                t.is_passable_up(id),
            ]
        };
        assert_eq!(dirs(0), [false; 4]);
        assert_eq!(dirs(1), [true; 4]);
        assert_eq!(dirs(2), [false, true, true, true]);
        assert_eq!(dirs(3), [false; 4]);
    }

    #[test]
    fn star_and_triangle_tiles_are_drawn_above_characters() {
        // The sample game's flags: a pillar top (★ | 0x200), a tree canopy
        // (▲ | 0x200), a trunk, a flower (0x200) and grass.
        let t = WolfTileSet {
            name: WolfString::default(),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: Vec::new(),
            passability_flags: vec![0x210, 0x300, 0x0F, 0x200, 0x00],
            past_end_passes: false,
        };
        let above: Vec<_> = (0..6).map(|id| t.is_drawn_above_characters(id)).collect();
        assert_eq!(above, [true, true, false, false, false, false]);
        assert!(t.is_star_above(0) && !t.is_star_above(1));
    }
}
