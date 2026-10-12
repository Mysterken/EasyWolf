//! `Data/MapData/*.mps`: map files.
//!
//! Layout (little-endian):
//! - Header (25 bytes, never compressed): `[0u8; 10]` prefix, `b"WOLFM\0"`,
//!   mode `u32` (`0x55` = UTF-8, `0x00` = Shift-JIS), version `u32`, marker `u8`.
//! - From version `0x65`: `dec_size: u32`, `enc_size: u32`, then an LZ4 block
//!   of `enc_size` bytes that decompresses to the payload. Older versions store
//!   the payload directly.
//! - Payload: name ([`WolfString`]), tileset ID, width, height, event count,
//!   (version `0x67`+: unknown `u32`, layer count), tile grid, events (each
//!   starting with `0x6F`; not decoded yet and skipped), `0x66` footer.
//! - The tile grid is stored layer by layer, each layer column by column
//!   (`x` outer, `y` inner). [`WolfMap::tiles`] is reordered to row-major.

use std::io::{Cursor, Read, Seek};

use binrw::{BinRead, Endian};

use crate::bounded::read_lz4_envelope;
use crate::error::{ParserError, ParserResult};
use crate::text::{WolfEncoding, WolfString};

pub const MAP_HEADER_PREFIX: [u8; 10] = [0u8; 10];
pub const MAP_MAGIC: [u8; 6] = *b"WOLFM\0";
pub const MAP_FOOTER_BYTE: u8 = 0x66;
/// First byte of every event record (reference: wolftrans `RPG::Map`).
pub const EVENT_MARKER: u8 = 0x6F;

/// Mode header value marking a UTF-8 (v3+) map.
const MODE_UTF8: u8 = 0x55;
/// First version whose payload is LZ4-compressed.
const VERSION_COMPRESSED: u32 = 0x65;
/// First version that stores the layer count explicitly.
const VERSION_LAYER_COUNT: u32 = 0x67;
/// Layer count of maps that predate [`VERSION_LAYER_COUNT`].
const DEFAULT_LAYER_COUNT: u32 = 3;

const FILE: &str = "Map (.mps)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfMap {
    pub is_utf8: bool,
    pub version: u32,
    pub name: WolfString,
    pub tileset_id: u32,
    pub width: u32,
    pub height: u32,
    pub layer_count: u32,
    /// `width * height * layer_count` tile IDs, layer by layer, each layer
    /// row-major: the tile at `(x, y)` on `layer` is at
    /// `(layer * height + y) * width + x`. Empty when the map omits its grid
    /// (UTF-8 maps whose grid starts with `-1`).
    pub tiles: Vec<u32>,
    pub footer_byte: u8,
}

impl WolfMap {
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    pub fn from_reader<R: Read + Seek>(reader: &mut R) -> ParserResult<Self> {
        let mut header_prefix = [0u8; 10];
        reader.read_exact(&mut header_prefix)?;
        if header_prefix != MAP_HEADER_PREFIX {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: "10 null bytes".into(),
                found: format!("{header_prefix:02X?}"),
            });
        }

        let mut magic = [0u8; 6];
        reader.read_exact(&mut magic)?;
        if magic != MAP_MAGIC {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: "WOLFM\\0".into(),
                found: format!("{magic:02X?}"),
            });
        }

        let mut mode_bytes = [0u8; 4];
        reader.read_exact(&mut mode_bytes)?;
        let is_utf8 = mode_bytes[0] == MODE_UTF8;

        let version = u32::read_le(reader)?;
        let _marker = u8::read_le(reader)?;

        let payload = if version >= VERSION_COMPRESSED {
            read_lz4_envelope(reader, FILE)?
        } else {
            let mut remaining = Vec::new();
            reader.read_to_end(&mut remaining)?;
            remaining
        };

        let mut p = Cursor::new(payload.as_slice());

        let encoding = WolfEncoding::from_is_utf8(is_utf8);
        let name = WolfString::read_with_encoding(&mut p, Endian::Little, encoding)?;
        let tileset_id = u32::read_le(&mut p)?;
        let width = u32::read_le(&mut p)?;
        let height = u32::read_le(&mut p)?;
        let event_count = u32::read_le(&mut p)?;
        let layer_count = if version >= VERSION_LAYER_COUNT {
            let _unknown = u32::read_le(&mut p)?;
            u32::read_le(&mut p)?
        } else {
            DEFAULT_LAYER_COUNT
        };

        let tile_count = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(layer_count))
            .ok_or_else(|| ParserError::CorruptedData {
                file: FILE,
                details: format!("tile count overflows: {width} x {height} x {layer_count}"),
            })? as usize;

        let grid_omitted = is_utf8 && {
            let start = p.position();
            let peek = i32::read_le(&mut p)?;
            if peek != -1 {
                p.set_position(start);
            }
            peek == -1
        };
        let tiles = if grid_omitted {
            Vec::new()
        } else {
            let column_major = read_tiles(&mut p, tile_count)?;
            to_row_major(&column_major, width as usize, height as usize)
        };

        if event_count > 0 {
            skip_events(&mut p)?;
        }

        let footer_byte = u8::read_le(&mut p)?;
        if footer_byte != MAP_FOOTER_BYTE {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: format!("{MAP_FOOTER_BYTE:#04X}"),
                found: format!("{footer_byte:#04X}"),
            });
        }

        Ok(WolfMap {
            is_utf8,
            version,
            name,
            tileset_id,
            width,
            height,
            layer_count,
            tiles,
            footer_byte,
        })
    }
}

/// Searches a `.mps` map file's payload for a hero map-transfer event command
/// (command 130 targeting the hero `-1`), returning the `(x, y)` target coordinates
/// if found (such as the opening transfer in `TitleMap.mps`).
pub fn find_hero_spawn_in_map_bytes(bytes: &[u8]) -> Option<(i32, i32)> {
    if bytes.len() < 25 {
        return None;
    }
    if bytes[..10] != MAP_HEADER_PREFIX || bytes[10..16] != MAP_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes.get(20..24)?.try_into().ok()?);
    let mut reader = Cursor::new(bytes);
    reader.set_position(25);
    let payload = if version >= VERSION_COMPRESSED {
        read_lz4_envelope(&mut reader, FILE).ok()?
    } else {
        bytes.get(25..)?.to_vec()
    };
    for window in payload.windows(16) {
        let cid = u32::from_le_bytes(window[0..4].try_into().ok()?);
        let target = i32::from_le_bytes(window[4..8].try_into().ok()?);
        if cid == 130 && target == -1 {
            let x = i32::from_le_bytes(window[8..12].try_into().ok()?);
            let y = i32::from_le_bytes(window[12..16].try_into().ok()?);
            return Some((x, y));
        }
    }
    None
}

/// Skips the event section, which is not decoded yet, leaving `p` on the
/// footer: the payload's last byte. The section must start with an event
/// marker, which also confirms the tile grid was consumed exactly.
fn skip_events(p: &mut Cursor<&[u8]>) -> ParserResult<()> {
    let start = usize::try_from(p.position()).unwrap_or(usize::MAX);
    let marker = p.get_ref().get(start).copied();
    if marker != Some(EVENT_MARKER) {
        return Err(ParserError::CorruptedData {
            file: FILE,
            details: format!(
                "expected event marker {EVENT_MARKER:#04X} after the tile grid, found {marker:02X?}"
            ),
        });
    }
    // The marker byte exists, so the payload is not empty.
    let footer = p.get_ref().len() - 1;
    p.set_position(footer as u64);
    Ok(())
}

/// Reads `count` little-endian `u32` tile IDs, failing up front if the payload is too short.
fn read_tiles(p: &mut Cursor<&[u8]>, count: usize) -> ParserResult<Vec<u32>> {
    let start = usize::try_from(p.position()).unwrap_or(usize::MAX);
    let available = p.get_ref().len().saturating_sub(start) / 4;
    if count > available {
        return Err(ParserError::CorruptedData {
            file: FILE,
            details: format!("tile grid declares {count} tiles, only {available} present"),
        });
    }
    (0..count).map(|_| Ok(u32::read_le(p)?)).collect()
}

/// Reorders layers stored column by column into row-major layers.
/// `tiles.len()` is a multiple of `width * height`.
fn to_row_major(tiles: &[u32], width: usize, height: usize) -> Vec<u32> {
    let cells = width * height;
    if cells == 0 {
        return tiles.to_vec();
    }
    tiles
        .chunks_exact(cells)
        .flat_map(|layer| {
            (0..height).flat_map(move |y| (0..width).map(move |x| layer[x * height + y]))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn header(mode: u8, version: u32, marker: u8) -> Vec<u8> {
        let mut bytes = MAP_HEADER_PREFIX.to_vec();
        bytes.extend_from_slice(&MAP_MAGIC);
        bytes.extend_from_slice(&[mode, 0, 0, 0]);
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.push(marker);
        bytes
    }

    fn u32s(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// A v2 Shift-JIS 2x1 map: uncompressed payload, implicit 3 layers, full grid.
    fn uncompressed_map() -> Vec<u8> {
        let mut bytes = header(0x00, 0x64, 0x65);
        bytes.extend(u32s(&[0])); // empty name
        bytes.extend(u32s(&[7, 2, 1, 0])); // tileset, width, height, events
        bytes.extend(u32s(&[1, 2, 3, 4, 5, 6])); // 2 * 1 * 3 tiles
        bytes.push(MAP_FOOTER_BYTE);
        bytes
    }

    fn compressed_map(payload: &[u8]) -> Vec<u8> {
        let compressed = lz4_flex::block::compress(payload);
        let mut bytes = header(MODE_UTF8, 0x67, 0x69);
        let len = |n: usize| u32::try_from(n).unwrap();
        bytes.extend(u32s(&[len(payload.len()), len(compressed.len())]));
        bytes.extend(compressed);
        bytes
    }

    #[test]
    fn parses_uncompressed_map_with_tiles() {
        let map = WolfMap::from_bytes(&uncompressed_map()).unwrap();
        assert!(!map.is_utf8);
        assert_eq!(map.tileset_id, 7);
        assert_eq!(map.layer_count, DEFAULT_LAYER_COUNT);
        assert_eq!(map.tiles, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn reorders_the_column_major_grid_to_row_major() {
        let mut bytes = header(0x00, 0x64, 0x00);
        bytes.extend(u32s(&[0])); // empty name
        bytes.extend(u32s(&[0, 3, 2, 0])); // tileset, 3 x 2, no events
        // Stored per layer by column: (0,0) (0,1) (1,0) (1,1) (2,0) (2,1).
        bytes.extend(u32s(&[1, 4, 2, 5, 3, 6])); // layer 1
        bytes.extend(u32s(&[11, 14, 12, 15, 13, 16])); // layer 2
        bytes.extend(u32s(&[21, 24, 22, 25, 23, 26])); // layer 3
        bytes.push(MAP_FOOTER_BYTE);
        let map = WolfMap::from_bytes(&bytes).unwrap();
        #[rustfmt::skip]
        let expected = vec![
            1, 2, 3,
            4, 5, 6,
            11, 12, 13,
            14, 15, 16,
            21, 22, 23,
            24, 25, 26,
        ];
        assert_eq!(map.tiles, expected);
    }

    #[test]
    fn parses_compressed_utf8_map_with_tiles() {
        let mut payload = u32s(&[0, 0, 1, 1, 0, 3, 2]); // name, ts, w, h, events, ?, layers
        payload.extend(u32s(&[10, 20]));
        payload.push(MAP_FOOTER_BYTE);
        let map = WolfMap::from_bytes(&compressed_map(&payload)).unwrap();
        assert_eq!(map.layer_count, 2);
        assert_eq!(map.tiles, vec![10, 20]);
    }

    /// A 0x0 map named `name_bytes` (no null terminator), grid omitted.
    fn named_map_payload(name_bytes: &[u8]) -> Vec<u8> {
        let mut payload = u32s(&[u32::try_from(name_bytes.len()).unwrap()]);
        payload.extend_from_slice(name_bytes);
        payload.extend(u32s(&[0, 0, 0, 0, 3, 3, u32::MAX]));
        payload.push(MAP_FOOTER_BYTE);
        payload
    }

    #[test]
    fn decodes_utf8_map_name() {
        let payload = named_map_payload("マップ".as_bytes());
        let map = WolfMap::from_bytes(&compressed_map(&payload)).unwrap();
        assert_eq!(map.name.as_str(), "マップ");
    }

    #[test]
    fn decodes_shift_jis_map_name() {
        let mut bytes = header(0x00, 0x64, 0x65);
        bytes.extend(u32s(&[6]));
        bytes.extend([0x83, 0x7D, 0x83, 0x62, 0x83, 0x76]); // "マップ" in Shift-JIS
        bytes.extend(u32s(&[0, 0, 0, 0])); // tileset, 0x0, no events: empty grid
        bytes.push(MAP_FOOTER_BYTE);
        let map = WolfMap::from_bytes(&bytes).unwrap();
        assert_eq!(map.name.as_str(), "マップ");
    }

    #[test]
    fn rejects_bad_prefix() {
        let mut bytes = uncompressed_map();
        bytes[0] = 1;
        assert!(matches!(
            WolfMap::from_bytes(&bytes),
            Err(ParserError::InvalidMagic { .. })
        ));
    }

    #[test]
    fn rejects_bad_magic() {
        let mut bytes = uncompressed_map();
        bytes[10] = b'X';
        assert!(matches!(
            WolfMap::from_bytes(&bytes),
            Err(ParserError::InvalidMagic { .. })
        ));
    }

    #[test]
    fn rejects_bad_footer() {
        let mut bytes = uncompressed_map();
        *bytes.last_mut().unwrap() = 0x00;
        assert!(matches!(
            WolfMap::from_bytes(&bytes),
            Err(ParserError::InvalidMagic { .. })
        ));
    }

    #[test]
    fn rejects_tile_grid_larger_than_payload() {
        let mut bytes = header(0x00, 0x64, 0x65);
        bytes.extend(u32s(&[0, 0, 0xFFFF, 0xFFFF, 0]));
        assert!(matches!(
            WolfMap::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }

    #[test]
    fn rejects_implausible_lz4_size() {
        let mut bytes = header(MODE_UTF8, 0x67, 0x69);
        bytes.extend(u32s(&[u32::MAX, 4, 0]));
        assert!(matches!(
            WolfMap::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }

    /// A 2 x 1 single-layer map with `event_count` events, whose tile grid is
    /// followed by `events` and then `footer`.
    fn map_with_events(event_count: u32, events: &[u8], footer: u8) -> Vec<u8> {
        let mut payload = u32s(&[0, 0, 2, 1, event_count, 3, 1]);
        payload.extend(u32s(&[7, 8])); // tile grid
        payload.extend_from_slice(events);
        payload.push(footer);
        compressed_map(&payload)
    }

    /// Two opaque event records, the second ending in a 0x66 byte that must
    /// not be mistaken for the footer.
    const EVENTS: [u8; 9] = [EVENT_MARKER, 0x39, 0x30, 0, 0, EVENT_MARKER, 1, 2, 0x66];

    #[test]
    fn skips_events_to_the_footer() {
        let map = WolfMap::from_bytes(&map_with_events(2, &EVENTS, MAP_FOOTER_BYTE)).unwrap();
        assert_eq!(map.tiles, vec![7, 8]);
        assert_eq!(map.footer_byte, MAP_FOOTER_BYTE);
    }

    #[test]
    fn skips_events_after_an_omitted_grid() {
        let mut payload = u32s(&[0, 0, 1, 1, 1, 3, 3]); // event_count = 1
        payload.extend(u32s(&[u32::MAX])); // grid omitted
        payload.extend([EVENT_MARKER, 0xAA, 0xBB]);
        payload.push(MAP_FOOTER_BYTE);
        let map = WolfMap::from_bytes(&compressed_map(&payload)).unwrap();
        assert!(map.tiles.is_empty());
    }

    #[test]
    fn rejects_events_without_their_marker() {
        // As if the real grid were one tile longer than declared: a tile value
        // sits where the event marker belongs.
        let mut events = vec![0x01, 0, 0, 0];
        events.extend(EVENTS);
        let result = WolfMap::from_bytes(&map_with_events(2, &events, MAP_FOOTER_BYTE));
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );
        // Declared events but nothing after the grid.
        let result = WolfMap::from_bytes(&map_with_events(1, &[], MAP_FOOTER_BYTE));
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn rejects_a_bad_footer_after_events() {
        let result = WolfMap::from_bytes(&map_with_events(2, &EVENTS, 0x00));
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn extracts_hero_transfer_spawn() {
        let mut events = vec![EVENT_MARKER];
        events.extend_from_slice(&130u32.to_le_bytes());
        events.extend_from_slice(&(-1i32).to_le_bytes());
        events.extend_from_slice(&15i32.to_le_bytes());
        events.extend_from_slice(&21i32.to_le_bytes());
        let map_bytes = map_with_events(1, &events, MAP_FOOTER_BYTE);
        assert_eq!(find_hero_spawn_in_map_bytes(&map_bytes), Some((15, 21)));
        assert_eq!(find_hero_spawn_in_map_bytes(b"invalid"), None);
    }
}
