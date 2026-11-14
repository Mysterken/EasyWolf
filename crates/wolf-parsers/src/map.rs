//! `Data/MapData/*.mps`: map files.
//!
//! Layout (little-endian):
//! - Header (25 bytes, never compressed): `[0u8; 10]` prefix, `b"WOLFM\0"`,
//!   mode `u32` (`0x55` = UTF-8, `0x00` = Shift-JIS), version `u32`, marker `u8`.
//! - From version `0x65`: `dec_size: u32`, `enc_size: u32`, then an LZ4 block
//!   of `enc_size` bytes that decompresses to the payload. Older versions store
//!   the payload directly.
//! - Payload: name ([`WolfString`]), tileset ID, width, height, event count,
//!   (version `0x67`+: unknown `u32`, layer count), tile grid, `event count`
//!   [`WolfMapEvent`]s, `0x66` footer: the payload's last byte.
//! - The tile grid is stored layer by layer, each layer column by column
//!   (`x` outer, `y` inner). [`WolfMap::tiles`] is reordered to row-major.
//!
//! Event: `0x6F`, magic `u32` `12345`, ID `u32`, name, `x: i32`, `y: i32`,
//! `page_count: u32`, `0u32`, `page_count` pages each starting with `0x79`,
//! `0x70`.
//!
//! Page: graphic tile ID `i32`, graphic name, direction, frame, opacity and
//! render mode (`u8` each), trigger `u8`, 4 condition operators `u8`, 4
//! condition variables `i32`, 4 condition values `i32`, 3 movement settings
//! `u8`, move type `u8`, flags `u8`, route flags `u8`, route command list,
//! `command_count: u32` commands ([`crate::command`]; with a `0x00` footer from
//! version `0x67`), `settings_len: u32` (at least 3) and that many bytes
//! (shadow graphic, contact range width and height, then any newer settings),
//! `0x7A`.

use std::io::{Cursor, Read, Seek};

use binrw::{BinRead, Endian};

use crate::bounded::{read_count, read_lz4_envelope, u32_to_usize};
use crate::command::{
    CommandFooter, EventCommand, Payload, RouteCommand, expect_byte, read_command,
    read_route_commands, read_str,
};
use crate::error::{ParserError, ParserResult};
use crate::text::{WolfEncoding, WolfString};

/// Ten leading zero bytes of a `.mps` header.
pub const MAP_HEADER_PREFIX: [u8; 10] = [0u8; 10];
/// Six magic bytes after the prefix, `WOLFM` and a null.
pub const MAP_MAGIC: [u8; 6] = *b"WOLFM\0";
/// Last byte of the payload.
pub const MAP_FOOTER_BYTE: u8 = 0x66;
/// First byte of every event record.
pub const MAP_EVENT_HEADER_BYTE: u8 = 0x6F;
/// `u32` following [`MAP_EVENT_HEADER_BYTE`].
pub const MAP_EVENT_MAGIC: u32 = 12345;
/// `u32` between an event's page count and its first page.
pub const MAP_EVENT_PAGES_PREFIX: u32 = 0;
/// Last byte of every event record.
pub const MAP_EVENT_FOOTER_BYTE: u8 = 0x70;
/// First byte of every event page.
pub const PAGE_HEADER_BYTE: u8 = 0x79;
/// Last byte of every event page.
pub const PAGE_FOOTER_BYTE: u8 = 0x7A;

/// Mode header value marking a UTF-8 (v3+) map.
const MODE_UTF8: u8 = 0x55;
/// First version whose payload is LZ4-compressed.
const VERSION_COMPRESSED: u32 = 0x65;
/// First version that stores the layer count explicitly.
const VERSION_LAYER_COUNT: u32 = 0x67;
/// Layer count of maps that predate [`VERSION_LAYER_COUNT`].
const DEFAULT_LAYER_COUNT: u32 = 3;
/// First version whose event commands end with a `0x00` footer.
const VERSION_COMMAND_FOOTER: u32 = 0x67;
/// Page settings every version stores: shadow graphic and contact range.
const BASE_PAGE_SETTINGS: usize = 3;

const FILE: &str = "Map (.mps)";

/// Upper bounds on the length fields, rejecting corrupt files before allocating.
/// They cap allocations; they are not editor limits.
const MAX_MAP_EVENTS: usize = 100_000;
const MAX_EVENT_PAGES: usize = 10_000;
const MAX_COMMANDS: usize = 100_000;
const MAX_PAGE_SETTINGS: usize = 256;

/// A deserialized `.mps` map: header fields, the tile grid and the events placed on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfMap {
    /// True when the file stores its text as UTF-8, false for Shift-JIS.
    pub is_utf8: bool,
    /// File format version (`0x65` and later are LZ4-compressed).
    pub version: u32,
    /// Map name.
    pub name: WolfString,
    /// ID of the tileset the map uses (an index into `TileSetData.dat`).
    pub tileset_id: u32,
    /// Width in tiles.
    pub width: u32,
    /// Height in tiles.
    pub height: u32,
    /// Number of tile layers (`3` for versions before `0x67`).
    pub layer_count: u32,
    /// `width * height * layer_count` tile IDs, layer by layer, each layer
    /// row-major: the tile at `(x, y)` on `layer` is at
    /// `(layer * height + y) * width + x`. Empty when the map omits its grid
    /// (UTF-8 maps whose grid starts with `-1`).
    pub tiles: Vec<u32>,
    /// Events placed on the map, in file order.
    pub events: Vec<WolfMapEvent>,
    /// Footer byte as read (`0x66`).
    pub footer_byte: u8,
}

/// An event placed on the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfMapEvent {
    /// Event ID, unique within the map.
    pub id: u32,
    /// Event name.
    pub name: WolfString,
    /// Tile coordinates.
    pub x: i32,
    /// Tile row of the event (tile coordinates, `y` grows downward).
    pub y: i32,
    /// The event's pages, in editor order.
    pub pages: Vec<WolfEventPage>,
}

/// One page of a [`WolfMapEvent`]: its graphic, start conditions, movement and
/// command list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfEventPage {
    /// Tileset tile drawn as the event, or `-1` when it uses
    /// [`Self::graphic_name`] (or shows nothing).
    pub graphic_tile_id: i32,
    /// Character sheet path, such as `CharaChip/Sprite.png`; empty when none.
    pub graphic_name: WolfString,
    /// Facing direction in numpad notation (`2` down, `4` left, `6` right,
    /// `8` up; `1`, `3`, `7`, `9` diagonals).
    pub direction: u8,
    /// Initial animation frame of the graphic.
    pub frame: u8,
    /// Graphic opacity, `0..=255`.
    pub opacity: u8,
    /// Graphic render mode byte, as stored.
    pub render_mode: u8,
    /// Start condition, `0..=4`, in the editor's list order: `0` confirm
    /// key (NPCs), `1` autorun (the title event), `2` parallel process, `3`
    /// player touch (map exits), `4` event touch.
    pub trigger_type: u8,
    /// The four extra start conditions, each comparing a variable to a value.
    /// Operator encoding not decoded yet (`0x20` unused, `0x21` seen when set).
    pub condition_operators: [u8; 4],
    /// Variable IDs the four extra start conditions compare.
    pub condition_variables: [i32; 4],
    /// Values the four extra start conditions compare against.
    pub condition_values: [i32; 4],
    /// Animation frequency, move speed and move frequency, each `0..=6`
    /// (default `[3, 3, 3]`, "3: Standard"). Accessors:
    /// [`Self::animation_frequency`], [`Self::move_speed`],
    /// [`Self::move_frequency`].
    pub movement_settings: [u8; 3],
    /// Autonomous movement, in the editor's list order ("Don't Move; Custom;
    /// Random; Toward Leader"): `0` none, `1` custom route ([`Self::route`]),
    /// `2` random, `3` toward the leader.
    pub move_type: u8,
    /// Option bits, [`page_options`]: idle and walk animation, fixed
    /// direction, pass-through, above characters, 1x1 hitbox, half-tile up.
    pub flags: u8,
    /// Custom route option bits (not decoded yet).
    pub route_flags: u8,
    /// Custom move route.
    pub route: Vec<RouteCommand>,
    /// The page's event command bytecode, see [`crate::command`].
    pub commands: Vec<EventCommand>,
    /// Shadow graphic ID, as stored.
    pub shadow_graphic: u8,
    /// Contact range extension, in tiles.
    pub contact_width: u8,
    /// Contact range extension, in tiles (height).
    pub contact_height: u8,
    /// Settings stored after the contact range (a few pages store one more
    /// byte); not decoded yet.
    pub extra_settings: Vec<u8>,
}

/// [`WolfEventPage::flags`] bits, one per checkbox of the editor's page
/// "Options". The order follows the community `wolfrpg-map-parser` and
/// fits the Sample Game: every NPC has `0x23` (both animations, 1x1
/// hitbox), chests `0x24` (fixed direction, no animation), invisible exits
/// `0x03` (no hitbox), and pages behind counters add `0x40`.
pub mod page_options {
    /// Steps in place while standing ("Idle Animation").
    pub const IDLE_ANIMATION: u8 = 0x01;
    /// Steps while moving ("Walk Animation").
    pub const WALK_ANIMATION: u8 = 0x02;
    /// Faces a fixed direction while moving ("Fixed Direction").
    pub const FIXED_DIRECTION: u8 = 0x04;
    /// Characters walk through the event ("Pass-Through").
    pub const PASS_THROUGH: u8 = 0x08;
    /// Drawn above characters ("Above Characters").
    pub const ABOVE_CHARACTERS: u8 = 0x10;
    /// Collision box is one tile ("1x1 Hitbox").
    pub const HITBOX_1X1: u8 = 0x20;
    /// Placed half a tile up ("Half-Tile Up").
    pub const HALF_TILE_UP: u8 = 0x40;
    /// Placed half a tile left (editor "Half-Tile Left"; Game.exe tests the
    /// option byte's sign).
    pub const HALF_TILE_LEFT: u8 = 0x80;
}

impl WolfEventPage {
    /// Returns whether any bit of `option` (see [`page_options`]) is set in [`Self::flags`].
    pub fn has_option(&self, option: u8) -> bool {
        self.flags & option != 0
    }

    /// Returns the animation frequency, `0..=6`.
    pub fn animation_frequency(&self) -> u8 {
        self.movement_settings[0]
    }

    /// Returns the move speed, `0..=6`.
    pub fn move_speed(&self) -> u8 {
        self.movement_settings[1]
    }

    /// Returns the move frequency, `0..=6`.
    pub fn move_frequency(&self) -> u8 {
        self.movement_settings[2]
    }

    /// Whether the page shows anything: a character sheet or a tile chip.
    pub fn has_graphic(&self) -> bool {
        !self.graphic_name.as_str().is_empty() || self.graphic_tile_id >= 0
    }
}

impl WolfMap {
    /// Parses a `.mps` image.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the header, a marker byte or a count is invalid, the LZ4 payload
    /// does not decompress or the data is truncated.
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    /// Parses a `.mps` map from `reader`, starting at its first byte.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the header, a marker byte or a count is invalid, the LZ4 payload
    /// does not decompress or the data is truncated.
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
        let event_count = read_count(&mut p, FILE, "event count", MAX_MAP_EVENTS)?;
        let layer_count = if version >= VERSION_LAYER_COUNT {
            let _unknown = u32::read_le(&mut p)?;
            u32::read_le(&mut p)?
        } else {
            DEFAULT_LAYER_COUNT
        };

        let tile_count = u32_to_usize(
            width
                .checked_mul(height)
                .and_then(|n| n.checked_mul(layer_count))
                .ok_or_else(|| ParserError::CorruptedData {
                    file: FILE,
                    details: format!("tile count overflows: {width} x {height} x {layer_count}"),
                })?,
        );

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
            to_row_major(&column_major, u32_to_usize(width), u32_to_usize(height))
        };

        let footer = if version >= VERSION_COMMAND_FOOTER {
            CommandFooter::Present
        } else {
            CommandFooter::Absent
        };
        let events = (0..event_count)
            .map(|_| read_event(&mut p, encoding, footer))
            .collect::<ParserResult<Vec<_>>>()?;

        let footer_byte = u8::read_le(&mut p)?;
        expect_byte(FILE, footer_byte, MAP_FOOTER_BYTE)?;
        let trailing = u64::try_from(payload.len())
            .unwrap_or(u64::MAX)
            .saturating_sub(p.position());
        if trailing > 0 {
            return Err(ParserError::CorruptedData {
                file: FILE,
                details: format!("{trailing} bytes after the {MAP_FOOTER_BYTE:#04X} footer"),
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
            events,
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
    if bytes.get(..10) != Some(&MAP_HEADER_PREFIX[..]) || bytes.get(10..16) != Some(&MAP_MAGIC[..])
    {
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
        let (cid, rest) = window.split_first_chunk::<4>()?;
        let (target, rest) = rest.split_first_chunk::<4>()?;
        if u32::from_le_bytes(*cid) == 130 && i32::from_le_bytes(*target) == -1 {
            let (x, rest) = rest.split_first_chunk::<4>()?;
            let (y, _) = rest.split_first_chunk::<4>()?;
            return Some((i32::from_le_bytes(*x), i32::from_le_bytes(*y)));
        }
    }
    None
}

fn read_event(
    p: &mut Payload<'_>,
    encoding: WolfEncoding,
    footer: CommandFooter,
) -> ParserResult<WolfMapEvent> {
    expect_byte(FILE, u8::read_le(p)?, MAP_EVENT_HEADER_BYTE)?;
    expect_u32(u32::read_le(p)?, MAP_EVENT_MAGIC)?;
    let id = u32::read_le(p)?;
    let name = read_str(p, encoding)?;
    let x = i32::read_le(p)?;
    let y = i32::read_le(p)?;
    let page_count = read_count(p, FILE, "event page count", MAX_EVENT_PAGES)?;
    expect_u32(u32::read_le(p)?, MAP_EVENT_PAGES_PREFIX)?;
    let pages = (0..page_count)
        .map(|_| read_page(p, encoding, footer))
        .collect::<ParserResult<Vec<_>>>()?;
    expect_byte(FILE, u8::read_le(p)?, MAP_EVENT_FOOTER_BYTE)?;
    Ok(WolfMapEvent {
        id,
        name,
        x,
        y,
        pages,
    })
}

fn read_page(
    p: &mut Payload<'_>,
    encoding: WolfEncoding,
    footer: CommandFooter,
) -> ParserResult<WolfEventPage> {
    expect_byte(FILE, u8::read_le(p)?, PAGE_HEADER_BYTE)?;
    let graphic_tile_id = i32::read_le(p)?;
    let graphic_name = read_str(p, encoding)?;
    let [direction, frame, opacity, render_mode, trigger_type] = read_bytes(p)?;
    let condition_operators = read_bytes(p)?;
    let condition_variables = read_i32_array(p)?;
    let condition_values = read_i32_array(p)?;
    let movement_settings = read_bytes(p)?;
    let move_type = u8::read_le(p)?;
    let [flags, route_flags] = read_bytes(p)?;
    let route = read_route_commands(p, FILE)?;
    let command_count = read_count(p, FILE, "command count", MAX_COMMANDS)?;
    let commands = (0..command_count)
        .map(|_| read_command(p, FILE, encoding, footer))
        .collect::<ParserResult<Vec<_>>>()?;
    let settings_len = read_count(p, FILE, "page settings length", MAX_PAGE_SETTINGS)?;
    let Some(extra_len) = settings_len.checked_sub(BASE_PAGE_SETTINGS) else {
        return Err(ParserError::CorruptedData {
            file: FILE,
            details: format!(
                "page settings length {settings_len} below the {BASE_PAGE_SETTINGS} every version stores"
            ),
        });
    };
    let [shadow_graphic, contact_width, contact_height] = read_bytes(p)?;
    let mut extra_settings = vec![0u8; extra_len];
    p.read_exact(&mut extra_settings)?;
    expect_byte(FILE, u8::read_le(p)?, PAGE_FOOTER_BYTE)?;
    Ok(WolfEventPage {
        graphic_tile_id,
        graphic_name,
        direction,
        frame,
        opacity,
        render_mode,
        trigger_type,
        condition_operators,
        condition_variables,
        condition_values,
        movement_settings,
        move_type,
        flags,
        route_flags,
        route,
        commands,
        shadow_graphic,
        contact_width,
        contact_height,
        extra_settings,
    })
}

fn read_bytes<const N: usize>(p: &mut Payload<'_>) -> ParserResult<[u8; N]> {
    let mut bytes = [0u8; N];
    p.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read_i32_array<const N: usize>(p: &mut Payload<'_>) -> ParserResult<[i32; N]> {
    let mut values = [0i32; N];
    for value in &mut values {
        *value = i32::read_le(p)?;
    }
    Ok(values)
}

fn expect_u32(found: u32, expected: u32) -> ParserResult<()> {
    if found != expected {
        return Err(ParserError::InvalidMagic {
            file: FILE,
            expected: format!("{expected:#010X}"),
            found: format!("{found:#010X}"),
        });
    }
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
    // An overflowing `width * height` only happens with zero layers, so no tiles.
    let Some(cells) = width.checked_mul(height).filter(|&cells| cells != 0) else {
        return tiles.to_vec();
    };
    let mut row_major = Vec::with_capacity(tiles.len());
    for layer in tiles.chunks_exact(cells) {
        // `height` is non-zero here: `cells` is non-zero.
        let columns: Vec<&[u32]> = layer.chunks_exact(height).collect();
        for y in 0..height {
            row_major.extend(columns.iter().filter_map(|column| column.get(y).copied()));
        }
    }
    row_major
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{CommandFooter, ROUTE_COMMAND_TERMINATOR};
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

    fn i32s(values: &[i32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// A [`WolfString`]: length (including the null terminator), bytes, null.
    fn wolf_str(bytes: &[u8]) -> Vec<u8> {
        let mut out = u32s(&[u32::try_from(bytes.len() + 1).unwrap()]);
        out.extend_from_slice(bytes);
        out.push(0);
        out
    }

    /// A command without a movement route, as stored from version `0x67`.
    fn command(opcode: u32, ints: &[i32], depth: u8, strs: &[&[u8]]) -> Vec<u8> {
        command_with(CommandFooter::Present, opcode, ints, depth, strs)
    }

    fn command_with(
        footer: CommandFooter,
        opcode: u32,
        ints: &[i32],
        depth: u8,
        strs: &[&[u8]],
    ) -> Vec<u8> {
        let mut b = vec![u8::try_from(ints.len() + 1).unwrap()];
        b.extend(u32s(&[opcode]));
        b.extend(i32s(ints));
        b.push(depth);
        b.push(u8::try_from(strs.len()).unwrap());
        for s in strs {
            b.extend(wolf_str(s));
        }
        b.push(0); // no route
        push_footer(&mut b, footer);
        b
    }

    fn push_footer(b: &mut Vec<u8>, footer: CommandFooter) {
        if footer == CommandFooter::Present {
            b.push(0);
        }
    }

    /// Opcode 201 moving event 5 with a one-step route (route command 0x0B, args 5, -6).
    fn route_command(footer: CommandFooter) -> Vec<u8> {
        let mut b = vec![2];
        b.extend(u32s(&[201]));
        b.extend(i32s(&[5]));
        b.extend([0, 0, 1]); // depth, no strings, route follows
        b.extend([0, 0, 0, 0, 0, 0x01]); // unknown, flags
        b.extend(u32s(&[1]));
        b.extend([0x0B, 2]);
        b.extend(i32s(&[5, -6]));
        b.extend(ROUTE_COMMAND_TERMINATOR);
        push_footer(&mut b, footer);
        b
    }

    /// Offsets, within [`sample_events`], of the first event's markers.
    #[derive(Debug, Default)]
    struct Markers {
        event_header: usize,
        event_magic: usize,
        pages_prefix: usize,
        page_header: usize,
        settings_len: usize,
        page_footer: usize,
        event_footer: usize,
    }

    /// One page; records its marker offsets in `m` when given.
    struct Page<'a> {
        tile: i32,
        graphic: &'a [u8],
        trigger: u8,
        /// First extra condition: operator, variable, value.
        condition: (u8, i32, i32),
        /// Route command list (count included).
        route: Vec<u8>,
        commands: Vec<Vec<u8>>,
    }

    fn push_page(b: &mut Vec<u8>, page: &Page<'_>, m: Option<&mut Markers>) {
        let page_header = b.len();
        b.push(PAGE_HEADER_BYTE);
        b.extend(i32s(&[page.tile]));
        b.extend(wolf_str(page.graphic));
        b.extend([6, 1, 255, 0, page.trigger]); // direction, frame, opacity, render mode
        let (operator, variable, value) = page.condition;
        b.extend([operator, 0x20, 0x20, 0x20]);
        b.extend(i32s(&[variable, 1_000_000, 1_000_000, 1_000_000]));
        b.extend(i32s(&[value, 0, 0, 0]));
        b.extend([3, 3, 3, 0]); // movement settings, move type
        b.extend([0x23, 0x02]); // flags, route flags
        b.extend(&page.route);
        b.extend(u32s(&[u32::try_from(page.commands.len()).unwrap()]));
        b.extend(page.commands.concat());
        let settings_len = b.len();
        b.extend(u32s(&[3]));
        b.extend([1, 4, 2]); // shadow, contact range
        let page_footer = b.len();
        b.push(PAGE_FOOTER_BYTE);
        if let Some(m) = m {
            m.page_header = page_header;
            m.settings_len = settings_len;
            m.page_footer = page_footer;
        }
    }

    fn push_event_header(b: &mut Vec<u8>, id: u32, name: &[u8], xy: (i32, i32), pages: u32) {
        b.push(MAP_EVENT_HEADER_BYTE);
        b.extend(u32s(&[MAP_EVENT_MAGIC, id]));
        b.extend(wolf_str(name));
        b.extend(i32s(&[xy.0, xy.1]));
        b.extend(u32s(&[pages, MAP_EVENT_PAGES_PREFIX]));
    }

    /// Two events named in `name_bytes`' encoding:
    /// 0. ID 0 "Npc" at (9, 15): one sheet-graphic action-key page with a
    ///    one-step custom route and three commands (message, opcode 201 with a
    ///    route, blank line).
    /// 1. ID 3 `name_bytes` at (7, 5): two tile-graphic touch pages without
    ///    commands, the second conditioned on variable 1100000 being 1.
    fn sample_events(name_bytes: &[u8]) -> (Vec<u8>, Markers) {
        sample_events_with(name_bytes, CommandFooter::Present)
    }

    fn sample_events_with(name_bytes: &[u8], footer: CommandFooter) -> (Vec<u8>, Markers) {
        let mut b = Vec::new();
        let mut m = Markers::default();

        push_event_header(&mut b, 0, b"Npc", (9, 15), 1);
        m.event_header = 0;
        m.event_magic = 1;
        m.pages_prefix = b.len() - 4;
        let mut route = u32s(&[1]);
        route.extend([0x0A, 0]);
        route.extend(ROUTE_COMMAND_TERMINATOR);
        let page = Page {
            tile: -1,
            graphic: b"CharaChip/Sprite.png",
            trigger: 0,
            condition: (0x20, 1_000_000, 0),
            route,
            commands: vec![
                command_with(footer, 101, &[], 0, &[b"Hello"]),
                route_command(footer),
                command_with(footer, 0, &[], 0, &[]),
            ],
        };
        push_page(&mut b, &page, Some(&mut m));
        m.event_footer = b.len();
        b.push(MAP_EVENT_FOOTER_BYTE);

        push_event_header(&mut b, 3, name_bytes, (7, 5), 2);
        for (tile, condition) in [(862, (0x20, 1_000_000, 0)), (870, (0x21, 1_100_000, 1))] {
            let page = Page {
                tile,
                graphic: b"",
                trigger: 3,
                condition,
                route: u32s(&[0]),
                commands: Vec::new(),
            };
            push_page(&mut b, &page, None);
        }
        b.push(MAP_EVENT_FOOTER_BYTE);
        (b, m)
    }

    fn assert_sample_events(events: &[WolfMapEvent], name: &str) {
        assert_eq!(events.len(), 2);

        let npc = &events[0];
        assert_eq!(npc.id, 0);
        assert_eq!(npc.name.as_str(), "Npc");
        assert_eq!((npc.x, npc.y), (9, 15));
        assert_eq!(npc.pages.len(), 1);
        let page = &npc.pages[0];
        assert_eq!(page.graphic_tile_id, -1);
        assert_eq!(page.graphic_name.as_str(), "CharaChip/Sprite.png");
        assert_eq!(
            (page.direction, page.frame, page.opacity, page.render_mode),
            (6, 1, 255, 0)
        );
        assert_eq!(page.trigger_type, 0);
        assert_eq!(page.condition_operators, [0x20; 4]);
        assert_eq!(page.condition_variables, [1_000_000; 4]);
        assert_eq!(page.condition_values, [0; 4]);
        assert_eq!((page.movement_settings, page.move_type), ([3, 3, 3], 0));
        assert_eq!((page.flags, page.route_flags), (0x23, 0x02));
        assert_eq!(
            page.route,
            vec![RouteCommand {
                id: 0x0A,
                args: vec![]
            }]
        );
        assert_eq!(
            (page.shadow_graphic, page.contact_width, page.contact_height),
            (1, 4, 2)
        );
        assert!(page.extra_settings.is_empty());

        let commands = &page.commands;
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].command_type, 101);
        assert_eq!(commands[0].str_args, vec![WolfString::new("Hello")]);
        assert_eq!(commands[1].command_type, 201);
        assert_eq!(commands[1].int_args, vec![5]);
        let route = commands[1].route.as_ref().unwrap();
        assert_eq!(route.flags, 0x01);
        assert_eq!(
            route.commands,
            vec![RouteCommand {
                id: 0x0B,
                args: vec![5, -6]
            }]
        );
        assert!(commands[2].is_blank());

        let prop = &events[1];
        assert_eq!(prop.id, 3);
        assert_eq!(prop.name.as_str(), name);
        assert_eq!((prop.x, prop.y), (7, 5));
        let tiles: Vec<_> = prop.pages.iter().map(|p| p.graphic_tile_id).collect();
        assert_eq!(tiles, vec![862, 870]);
        let open = &prop.pages[1];
        assert_eq!(open.trigger_type, 3);
        assert!(open.graphic_name.as_str().is_empty());
        assert_eq!(open.condition_operators, [0x21, 0x20, 0x20, 0x20]);
        assert_eq!(open.condition_variables[0], 1_100_000);
        assert_eq!(open.condition_values[0], 1);
        assert!(open.route.is_empty());
        assert!(open.commands.is_empty());
    }

    #[test]
    fn parses_map_without_events() {
        let map = WolfMap::from_bytes(&map_with_events(0, &[], MAP_FOOTER_BYTE)).unwrap();
        assert_eq!(map.tiles, vec![7, 8]);
        assert_eq!(map.events, vec![]);
        assert_eq!(map.footer_byte, MAP_FOOTER_BYTE);
    }

    #[test]
    fn parses_events_after_the_tile_grid() {
        let (events, _) = sample_events("テスト".as_bytes());
        let map = WolfMap::from_bytes(&map_with_events(2, &events, MAP_FOOTER_BYTE)).unwrap();
        assert_eq!(map.tiles, vec![7, 8]);
        assert_sample_events(&map.events, "テスト");
        assert_eq!(map.footer_byte, MAP_FOOTER_BYTE);
    }

    #[test]
    fn parses_a_single_event() {
        let (events, m) = sample_events(b"Box");
        let first = &events[..=m.event_footer];
        let map = WolfMap::from_bytes(&map_with_events(1, first, MAP_FOOTER_BYTE)).unwrap();
        assert_eq!(map.events.len(), 1);
        assert_eq!(map.events[0].name.as_str(), "Npc");
        assert_eq!(map.events[0].pages[0].commands.len(), 3);
    }

    #[test]
    fn parses_events_after_an_omitted_grid() {
        let (events, _) = sample_events(b"Box");
        let mut payload = u32s(&[0, 0, 1, 1, 2, 3, 3]); // event_count = 2
        payload.extend(u32s(&[u32::MAX])); // grid omitted
        payload.extend(events);
        payload.push(MAP_FOOTER_BYTE);
        let map = WolfMap::from_bytes(&compressed_map(&payload)).unwrap();
        assert!(map.tiles.is_empty());
        assert_sample_events(&map.events, "Box");
    }

    #[test]
    fn parses_legacy_commands_without_footer() {
        // Version 0x64, Shift-JIS: commands end at the route flag or route.
        let sjis = [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76]; // "マップ"
        let (events, _) = sample_events_with(&sjis, CommandFooter::Absent);
        let mut bytes = header(0x00, 0x64, 0x65);
        bytes.extend(u32s(&[0, 0, 1, 1, 2])); // name, tileset, 1 x 1, 2 events
        bytes.extend(u32s(&[1, 2, 3])); // 3 implicit layers
        bytes.extend(events);
        bytes.push(MAP_FOOTER_BYTE);
        let map = WolfMap::from_bytes(&bytes).unwrap();
        assert!(!map.is_utf8);
        assert_sample_events(&map.events, "マップ");
    }

    #[test]
    fn rejects_corrupt_event_markers() {
        let (events, m) = sample_events(b"Box");
        let offsets = [
            m.event_header,
            m.event_magic,
            m.pages_prefix,
            m.page_header,
            m.page_footer,
            m.event_footer,
        ];
        for offset in offsets {
            let mut corrupt = events.clone();
            corrupt[offset] ^= 0x01;
            let result = WolfMap::from_bytes(&map_with_events(2, &corrupt, MAP_FOOTER_BYTE));
            assert!(
                matches!(result, Err(ParserError::InvalidMagic { .. })),
                "offset {offset}: {result:?}"
            );
        }
    }

    #[test]
    fn rejects_events_without_their_marker() {
        // As if the real grid were one tile longer than declared: a tile value
        // sits where the event marker belongs.
        let (events, _) = sample_events(b"Box");
        let mut shifted = u32s(&[1]);
        shifted.extend(events);
        let result = WolfMap::from_bytes(&map_with_events(2, &shifted, MAP_FOOTER_BYTE));
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
        // Declared events but nothing after the grid.
        let result = WolfMap::from_bytes(&map_with_events(1, &[], MAP_FOOTER_BYTE));
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn rejects_fewer_events_than_declared() {
        let (events, _) = sample_events(b"Box");
        let result = WolfMap::from_bytes(&map_with_events(3, &events, MAP_FOOTER_BYTE));
        assert!(result.is_err(), "{result:?}");
    }

    #[test]
    fn rejects_a_bad_footer_after_events() {
        let (events, _) = sample_events(b"Box");
        let result = WolfMap::from_bytes(&map_with_events(2, &events, 0x00));
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn rejects_bytes_after_the_footer() {
        let mut payload = u32s(&[0, 0, 2, 1, 0, 3, 1]);
        payload.extend(u32s(&[7, 8]));
        payload.extend([MAP_FOOTER_BYTE, 0x00]);
        let result = WolfMap::from_bytes(&compressed_map(&payload));
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );

        // One event fewer declared than present: the second is left over.
        let (events, _) = sample_events(b"Box");
        let result = WolfMap::from_bytes(&map_with_events(1, &events, MAP_FOOTER_BYTE));
        assert!(result.is_err(), "{result:?}");
    }

    #[test]
    fn rejects_excessive_counts() {
        let mut payload = u32s(&[0, 0, 2, 1, u32::MAX, 3, 1]);
        payload.extend(u32s(&[7, 8]));
        payload.push(MAP_FOOTER_BYTE);
        let result = WolfMap::from_bytes(&compressed_map(&payload));
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );

        let (mut events, m) = sample_events(b"Box");
        let page_count = m.pages_prefix - 4;
        events[page_count..m.pages_prefix].copy_from_slice(&u32::MAX.to_le_bytes());
        let result = WolfMap::from_bytes(&map_with_events(2, &events, MAP_FOOTER_BYTE));
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn rejects_truncated_events() {
        let (events, m) = sample_events(b"Box");
        let cuts = [
            m.event_magic,
            m.pages_prefix,
            m.page_header + 1,
            m.settings_len,
            m.page_footer,
            m.event_footer,
            events.len() - 1,
        ];
        for len in cuts {
            let result = WolfMap::from_bytes(&map_with_events(2, &events[..len], MAP_FOOTER_BYTE));
            assert!(result.is_err(), "length {len} parsed");
        }
    }

    #[test]
    fn rejects_commands_whose_footer_does_not_match_the_version() {
        // Version 0x67 commands must end with the footer.
        let (events, _) = sample_events_with(b"Box", CommandFooter::Absent);
        let result = WolfMap::from_bytes(&map_with_events(2, &events, MAP_FOOTER_BYTE));
        assert!(result.is_err(), "{result:?}");
    }

    /// Replaces the first page's 3 settings bytes (`[1, 4, 2]`) with `settings`.
    fn with_page_settings(settings: &[u8]) -> Vec<u8> {
        let (events, m) = sample_events(b"Box");
        let mut out = events[..m.settings_len].to_vec();
        out.extend(u32s(&[u32::try_from(settings.len()).unwrap()]));
        out.extend_from_slice(settings);
        out.extend_from_slice(&events[m.page_footer..]);
        out
    }

    #[test]
    fn keeps_settings_past_the_contact_range() {
        let events = with_page_settings(&[0, 5, 6, 1]);
        let map = WolfMap::from_bytes(&map_with_events(2, &events, MAP_FOOTER_BYTE)).unwrap();
        let page = &map.events[0].pages[0];
        assert_eq!(
            (page.shadow_graphic, page.contact_width, page.contact_height),
            (0, 5, 6)
        );
        assert_eq!(page.extra_settings, vec![1]);
    }

    #[test]
    fn rejects_page_settings_shorter_than_the_contact_range() {
        let events = with_page_settings(&[0, 5]);
        let result = WolfMap::from_bytes(&map_with_events(2, &events, MAP_FOOTER_BYTE));
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn extracts_hero_transfer_spawn() {
        let mut events = Vec::new();
        push_event_header(&mut events, 0, b"Transfer", (1, 1), 1);
        let page = Page {
            tile: -1,
            graphic: b"",
            trigger: 1,
            condition: (0x20, 1_000_000, 0),
            route: u32s(&[0]),
            commands: vec![command(130, &[-1, 15, 21, 2], 0, &[])],
        };
        push_page(&mut events, &page, None);
        events.push(MAP_EVENT_FOOTER_BYTE);
        let map_bytes = map_with_events(1, &events, MAP_FOOTER_BYTE);
        assert_eq!(find_hero_spawn_in_map_bytes(&map_bytes), Some((15, 21)));
        assert_eq!(find_hero_spawn_in_map_bytes(b"invalid"), None);

        let map = WolfMap::from_bytes(&map_bytes).unwrap();
        let transfer = &map.events[0].pages[0].commands[0];
        assert_eq!(transfer.command_type, 130);
        assert_eq!(transfer.int_args, vec![-1, 15, 21, 2]);
    }

    /// The seeds of the `fuzz_map` libFuzzer target, from the builders above: valid maps of every
    /// layout the parser reads. Without them the fuzzer cannot guess the 16-byte header and stays
    /// at the first check (`just fuzz-parsers` passes this folder to it as a read-only corpus).
    fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        // Version 0x64, Shift-JIS, named "マップ", 0x0 grid.
        let mut named_sjis = header(0x00, 0x64, 0x65);
        named_sjis.extend(u32s(&[6]));
        named_sjis.extend([0x83, 0x7D, 0x83, 0x62, 0x83, 0x76]);
        named_sjis.extend(u32s(&[0, 0, 0, 0]));
        named_sjis.push(MAP_FOOTER_BYTE);

        // Version 0x67, UTF-8, LZ4: a 2-layer grid and a named map.
        let mut grid = u32s(&[0, 0, 1, 1, 0, 3, 2]);
        grid.extend(u32s(&[10, 20]));
        grid.push(MAP_FOOTER_BYTE);

        // Events: two events with pages, conditions, a route and commands.
        let (events, _) = sample_events("テスト".as_bytes());

        // The same events with the grid omitted.
        let (omitted_events, _) = sample_events(b"Box");
        let mut omitted = u32s(&[0, 0, 1, 1, 2, 3, 3]);
        omitted.extend(u32s(&[u32::MAX]));
        omitted.extend(omitted_events);
        omitted.push(MAP_FOOTER_BYTE);

        // Version 0x64: commands without the footer byte.
        let sjis = [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76];
        let (legacy_events, _) = sample_events_with(&sjis, CommandFooter::Absent);
        let mut legacy = header(0x00, 0x64, 0x65);
        legacy.extend(u32s(&[0, 0, 1, 1, 2]));
        legacy.extend(u32s(&[1, 2, 3]));
        legacy.extend(legacy_events);
        legacy.push(MAP_FOOTER_BYTE);

        // A player transfer (command 130), the one `find_hero_spawn_in_map_bytes` reads.
        let mut transfer_events = Vec::new();
        push_event_header(&mut transfer_events, 0, b"Transfer", (1, 1), 1);
        let page = Page {
            tile: -1,
            graphic: b"",
            trigger: 1,
            condition: (0x20, 1_000_000, 0),
            route: u32s(&[0]),
            commands: vec![command(130, &[-1, 15, 21, 2], 0, &[])],
        };
        push_page(&mut transfer_events, &page, None);
        transfer_events.push(MAP_EVENT_FOOTER_BYTE);

        vec![
            ("v2_sjis_uncompressed.mps", uncompressed_map()),
            ("v2_sjis_named.mps", named_sjis),
            ("v2_sjis_legacy_commands.mps", legacy),
            ("v3_utf8_grid.mps", compressed_map(&grid)),
            (
                "v3_utf8_named.mps",
                compressed_map(&named_map_payload("マップ".as_bytes())),
            ),
            (
                "v3_utf8_no_events.mps",
                map_with_events(0, &[], MAP_FOOTER_BYTE),
            ),
            (
                "v3_utf8_events.mps",
                map_with_events(2, &events, MAP_FOOTER_BYTE),
            ),
            ("v3_utf8_events_omitted_grid.mps", compressed_map(&omitted)),
            (
                "v3_utf8_transfer.mps",
                map_with_events(1, &transfer_events, MAP_FOOTER_BYTE),
            ),
        ]
    }

    fn fuzz_seed_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/fuzz_map")
    }

    #[test]
    fn the_fuzz_seeds_on_disk_are_valid_maps() {
        // A parser change that stops reading a seed makes the fuzzer start from nothing again:
        // regenerate them (see `regenerate_the_fuzz_seeds`).
        let dir = fuzz_seed_dir();
        let mut found = 0;
        for entry in std::fs::read_dir(&dir).expect("fuzz/seeds/fuzz_map exists") {
            let path = entry.expect("a directory entry").path();
            let bytes = std::fs::read(&path).expect("a readable seed");
            WolfMap::from_bytes(&bytes).unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
            found += 1;
        }
        assert_eq!(found, fuzz_seeds().len(), "a seed is missing or left over");
    }

    /// `cargo test -p wolf-parsers --lib -- --ignored regenerate_the_fuzz_seeds` (or
    /// `just t wolf-parsers --run-ignored only -E 'test(regenerate_the_fuzz_seeds)'`).
    #[test]
    #[ignore = "writes fuzz/seeds/fuzz_map"]
    fn regenerate_the_fuzz_seeds() {
        let dir = fuzz_seed_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, bytes) in fuzz_seeds() {
            WolfMap::from_bytes(&bytes).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            std::fs::write(dir.join(name), bytes).unwrap();
        }
    }
}
