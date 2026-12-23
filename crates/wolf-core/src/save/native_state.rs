//! The native game state of a save: its layout (`StateLayout`), the characters, map,
//! pictures and tail decoded from it.

use super::*;
use crate::picture::AttachLayer;
use crate::picture_effect::{AutoPatternState, ShiftState};
use crate::screen_mask::MaskRecord;

/// The layout of a Game.exe state stream. The stream is not self-describing:
/// the header record's version magic picks the layout. Each variant is named
/// for the engine generation whose build writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateLayout {
    /// Version magic `0x7D` (a WOLF 2 build): no header maps, the map events
    /// inside the map record, the party after the variable store, an older,
    /// shorter character record, and no keyed table or list.
    Version200,
    /// Version magic `0x9B` (an early 3.x build with UTF-8 text): no event
    /// tail after a map event, no virtual-getter pair or trailing flag in a
    /// character.
    Version300Utf8,
    /// Version magic `0x9E` (the Sample Game build), and the v3.05 to v3.651
    /// builds (`0x8A`, `0x8B`, `0x8F` to `0x92`, `0x99`, `0x9C`), which write
    /// it without the fields of the later builds.
    Version224,
    /// Version magic `0xA0` (the later 3.x build): the system block holds one
    /// more `i32`.
    Version300,
}

/// The version magic of the [`StateLayout::Version200`] layout.
pub(crate) const V200_MAGIC: u16 = 0x7D;

/// The other version magics the [`StateLayout::Version200`] layout is read
/// under: early v2.00 and v2.20 to v2.24z.
pub(super) const V200_EARLY_MAGIC: u16 = 0x7B;

/// The v2.20 version magic, read under [`StateLayout::Version200`].
pub(crate) const V220_MAGIC: u16 = 0x7F;

pub(crate) const V200_LATE_MAGIC: u16 = 0x80;

impl StateLayout {
    /// The layout a header record with `magic` is read with; `None` for any
    /// other build. The v3.05 to v3.651 builds (`0x8A..=0x9C`, but `0x9B`) write
    /// the `0x9E` layout without the fields of the later builds, which the
    /// stream's reader and writer leave out by the magic.
    pub fn from_magic(magic: u16) -> Option<Self> {
        match magic {
            V200_EARLY_MAGIC | V200_MAGIC | V220_MAGIC | V200_LATE_MAGIC => Some(Self::Version200),
            0x9B => Some(Self::Version300Utf8),
            0x8A | 0x8B | 0x8C | 0x8F | 0x90 | 0x91 | 0x92 | 0x99 | 0x9C | 0x9E => {
                Some(Self::Version224)
            }
            0x9F | 0xA0 => Some(Self::Version300),
            _ => None,
        }
    }

    /// The container a fresh save of this layout starts in: the v2 game (a
    /// WOLF 2 build) reads only the 10-byte-header container, with no
    /// compression; a later build's is the LZ4 one of v3.5, which the save's
    /// own magic then turns into that build's ([`NativeContainer::for_magic`]).
    pub fn default_container(self) -> NativeContainer {
        match self {
            Self::Version200 => NativeContainer::V2,
            Self::Version300Utf8 | Self::Version224 | Self::Version300 => NativeContainer::V3 {
                mode: V3Mode::Swapped,
                salt: 0,
                byte11: 0,
                byte14: 0,
            },
        }
    }

    /// The version magic of the build, as the header record stores it.
    pub fn version_magic(self) -> u16 {
        match self {
            Self::Version200 => V200_MAGIC,
            Self::Version300Utf8 => 0x9B,
            Self::Version224 => 0x9E,
            Self::Version300 => 0xA0,
        }
    }

    /// Whether characters hold the two virtual-getter `i32` and the trailing
    /// flag, and map events the event tail.
    pub(crate) fn has_extended_characters(self) -> bool {
        matches!(self, Self::Version224 | Self::Version300)
    }
}

/// A character of the state stream (a map event, the hero or a follower), the
/// fields the spec names; the rest of the object is skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCharacter {
    /// A map event's ID, `-2` for the hero, `-3..=-7` for the followers.
    pub id: i32,
    /// The position in half tiles (a tile is half of it, rounded down).
    pub half_tile: (i32, i32),
    /// The character sheet file (`CharaChip/…png`), `""` for none.
    pub graphic: String,
    /// The facing, numpad 1..9.
    pub direction: i16,
    /// The erased flag as stored (in the `0x7D` layout).
    pub erased: bool,
    /// The height off the ground (in the `0x7D` layout); 0 when the run is
    /// short.
    pub height: i32,
    /// The character's kind (in the `0x9B` layout): 1 holds the interpreter state
    /// of a running event. 0 in the `0x7D` layout, whose record has no kind.
    pub kind: i32,
    /// The route instruction pointer: the index of the movement route command to run next.
    /// In the `0x7D` layout it sits, and a negative value reads as 0.
    pub route_index: i16,
    /// The forced route (command 201) the character was on: the flag, the route and the index. `None` without one, and in the `0x7D` layout.
    pub forced_route: Option<SavedRoute>,
    /// The opacity (the `0x7D` layout's): the first word of the run, clamped to
    /// `0..=255`; 255 when the run is short.
    pub opacity: u8,
    /// The move speed (the second word of the counters run): clamped to `0..=255`;
    /// 3, "Standard", when the run is short.
    pub move_speed: u8,
    /// Clipped by the screen mask (never in the `0x7D` layout).
    pub masked: bool,
    /// The map chip it is drawn with; -1 for none.
    pub tile: i32,
    /// The attached pictures: slot, picture ID and "no map zoom"
    /// ([`crate::native_stream::Character::attachments`]).
    pub attachments: Vec<(AttachLayer, i32, bool)>,
}

/// The map record of the state stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeMapState {
    /// The map's ID.
    pub id: i32,
    /// The screen scroll in quarter pixels.
    pub camera: (i32, i32),
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    /// The map's events as characters, in stream order.
    pub events: Vec<NativeCharacter>,
}

/// What the state stream of a Game.exe save says about the map, the hero and
/// the party (stages C1 and C2 of the spec); every other field is skipped.
/// The `0x7D` layout's system record is kept whole, so its music is `""` at
/// the default levels; its play time is the `u32` at byte 2 of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeState {
    /// The layout of the state stream.
    pub layout: StateLayout,
    /// The map record.
    pub map: NativeMapState,
    /// The music playing (system block), `""` for none.
    pub bgm: String,
    /// The volume of the music playing, 100 when the block lacks it.
    pub bgm_volume: i32,
    /// The pitch of the music playing, 100 when the block lacks it.
    pub bgm_pitch: i32,
    /// The pan of the music playing, 0 when the block lacks it.
    pub bgm_pan: i32,
    /// The background sounds playing, by channel (system block table; channel 0 of the
    /// `0x7D` record).
    pub bgs: BTreeMap<i32, SavedBgs>,
    /// The play time in whole seconds (system block, system variable 29).
    pub play_seconds: Option<i32>,
    /// The frames played (system block), 60 to the second.
    pub play_frames: Option<i32>,
    /// The map's tiles; `None` when the stream tells the reader to take them from the map file.
    pub tiles: Option<MapTiles>,
    /// The hero's character.
    pub hero: NativeCharacter,
    /// The followers, party slot 1 first.
    pub followers: Vec<NativeCharacter>,
}

/// Why a state stream could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    /// The header record's version magic is not one of the decoded layouts.
    UnsupportedVersion(u16),
    /// The stream ends inside a field.
    Truncated,
    /// A count, length or id is outside what the layout allows, or the walk
    /// did not reach the hero block.
    Malformed,
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(magic) => {
                write!(f, "the state layout of version {magic:#x} is not decoded")
            }
            Self::Truncated => f.write_str("the save's state stream is cut short"),
            Self::Malformed => f.write_str("the save's state stream does not follow its layout"),
        }
    }
}

impl std::error::Error for StateError {}

impl NativeSave {
    /// The map, hero and party the state stream holds (stages C1 and C2),
    /// read in the layout the header record's version magic picks. The read
    /// is checked at the hero block: the hero is id `-2` and the followers
    /// `-3`, `-4`, …, or the layout did not fit.
    pub fn native_state(&self) -> Result<NativeState, StateError> {
        let (layout, mut reader) = self.state_reader()?;
        let head = reader.head()?;
        let encoding = self.encoding;
        let character = |c: &Character| NativeCharacter {
            id: c.id,
            forced_route: forced_route(layout, c),
            half_tile: c.half_tile,
            graphic: c.graphic.text(encoding),
            direction: c.direction,
            erased: c.raw_c0_ba.bytes.get(4).is_some_and(|&flag| flag != 0),
            height: c
                .raw_c0_ba
                .bytes
                .first_chunk::<4>()
                .map_or(0, |b| i32::from_le_bytes(*b)),
            kind: c.kind,
            opacity: c.raw_48_4a.bytes.first_chunk().map_or(u8::MAX, |b| {
                u8::try_from(i16::from_le_bytes(*b).clamp(0, 255)).unwrap_or(u8::MAX)
            }),
            move_speed: c
                .raw_counters
                .bytes
                .get(MOVE_SPEED_AT..)
                .and_then(|b| b.first_chunk())
                .map_or(3, |b| {
                    u8::try_from(i16::from_le_bytes(*b).clamp(0, 255)).unwrap_or(u8::MAX)
                }),
            route_index: {
                let index = counter(c, ROUTE_INDEX_AT);
                // The `0x7D` layout's index reads as none when negative.
                if layout == StateLayout::Version200 {
                    index.max(0)
                } else {
                    index
                }
            },
            masked: c.mask_flag(),
            tile: c
                .raw_44
                .bytes
                .first_chunk()
                .map_or(-1, |b| i32::from_le_bytes(*b)),
            attachments: c.attachments(),
        };
        let levels = head.system.bgm_levels();
        Ok(NativeState {
            layout,
            map: NativeMapState {
                id: head.map.id,
                camera: head.map.camera,
                size: head.map.size,
                events: head
                    .map
                    .events
                    .iter()
                    .map(|event| character(&event.character))
                    .collect(),
            },
            bgm: head
                .system
                .bgm()
                .map(|bgm| bgm.text(encoding))
                .unwrap_or_default(),
            bgm_volume: levels.map_or(100, |l| l.volume),
            bgm_pitch: levels.map_or(100, |l| l.pitch),
            bgm_pan: levels.map_or(0, |l| l.pan),
            bgs: saved_bgs(&head.system.bgs_channels(), encoding),
            play_seconds: head.system.play_seconds(),
            play_frames: head.system.play_frames(),
            tiles: (!head.map.tiles_from_map_file).then(|| MapTiles {
                size: head.map.size,
                ids: head.map.tiles.clone(),
            }),
            hero: character(&head.hero),
            followers: head.followers.iter().map(character).collect(),
        })
    }

    /// The pictures and the changeable database the tail of the state stream
    /// holds (stage D2): the read of [`Self::native_state`], the rest of the
    /// hero block, the picture section, the record list, the marker and
    /// the database. The read must reach the closing zero byte.
    pub fn native_tail(&self) -> Result<NativeTail, StateError> {
        let stream = self.native_stream()?;
        let encoding = self.encoding;
        let cdb = stream.cdb.iter().map(|ty| ty.decode(encoding)).collect();
        Ok(NativeTail {
            pictures: stream
                .pictures
                .iter()
                .filter(|picture| !(picture.is_erased() || picture.is_erasing()))
                .map(|picture| NativePicture::from_stream(picture, encoding))
                .collect(),
            mask: stream
                .list
                .iter()
                .filter_map(|entry| MaskRecord::from_entry(entry, encoding))
                .collect(),
            cdb,
            unread: stream.trailer.len(),
        })
    }

    /// The whole state stream as a typed, lossless tree
    /// ([`NativeStream`]): [`NativeStream::write`] gives the stream's bytes
    /// back.
    pub fn native_stream(&self) -> Result<NativeStream, StateError> {
        let (_, mut reader) = self.state_reader()?;
        let head = reader.head()?;
        reader.finish(head)
    }

    /// Whether the header's version magic is `0x80` (v2.20 to v2.24z), whose system
    /// record can end in eight more bytes than the `0x7D` one.
    fn is_v200_late(&self) -> bool {
        self.header.version_magic == V200_LATE_MAGIC
    }

    /// The screen tone the system block holds: 32 bytes in the
    /// v2.24 and v3 layouts, and at offset 62 of the v2.00 system record.
    pub fn screen_tone(&self) -> Option<ScreenTone> {
        let (layout, _) = self.state_reader().ok()?;
        let stream = self.native_stream().ok()?;
        let raw = |wanted: fn(&str) -> bool| {
            stream.system.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if wanted(raw.name) => Some(raw),
                _ => None,
            })
        };
        if layout == StateLayout::Version200 {
            let record = raw(|name| name.starts_with("0x7D system record"))?;
            record.bytes.get(62..94).and_then(ScreenTone::from_raw)
        } else {
            let tone = raw(|name| name == "+0x914 +0x926 +0x928 +0x92a +0x930 +0x932")?;
            ScreenTone::from_raw(&tone.bytes)
        }
    }

    /// The map zoom the map record holds (the 11 words).
    pub fn map_zoom(&self) -> Option<MapZoom> {
        self.native_stream().ok()?.map.map_zoom()
    }

    /// A reader at the start of the state stream, and the layout it follows.
    pub(super) fn state_reader(&self) -> Result<(StateLayout, StateReader<'_>), StateError> {
        let magic = self.header.version_magic;
        let layout = StateLayout::from_magic(magic).ok_or(StateError::UnsupportedVersion(magic))?;
        let reader = StateReader::for_build(&self.state, layout, magic, self.is_v200_late());
        Ok((layout, reader))
    }
}

/// The background sounds a system block holds, by channel, as `encoding` reads their names;
/// a channel with no file is not playing. A pitch of 0 or less reads 100, as for the music.
pub(crate) fn saved_bgs(
    channels: &[BgsChannelState],
    encoding: WolfEncoding,
) -> BTreeMap<i32, SavedBgs> {
    channels
        .iter()
        .filter_map(|channel| {
            let file = channel.file.text(encoding);
            (!file.is_empty()).then(|| {
                (
                    channel.channel,
                    SavedBgs {
                        file,
                        volume: channel.volume,
                        pitch: bgm_pitch_percent(channel.pitch),
                        pan: channel.pan,
                        number: (channel.number >= 0).then_some(channel.number),
                    },
                )
            })
        })
        .collect()
}

/// A picture of the state stream, the fields a restore uses. Positions are whole pixels
/// (the stream truncates the doubles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePicture {
    /// The picture ID.
    pub id: i32,
    /// The picture was erased and only its slot remains
    /// ([`NativeSave::native_tail`] leaves such records out).
    pub erased: bool,
    /// A text picture, whose `text` is the text.
    pub is_text: bool,
    /// A window picture.
    pub is_window: bool,
    /// The image file, or the text of a text picture.
    pub text: String,
    /// A window's width and height, or a file picture's sheet divisions
    /// across and down.
    pub window_size: (i32, i32),
    /// The animation pattern.
    pub pattern: i32,
    /// The opacity, `0..=255`.
    pub opacity: i32,
    /// The position in pixels.
    pub position: (i32, i32),
    /// Zoom width and height, percent.
    pub zoom: (i32, i32),
    /// Tenths of a degree.
    pub angle: i32,
    /// Drawing order: pictures are drawn by ascending order, then number.
    pub z_order: i32,
    /// The free transform corners (set), at their target.
    pub free_transform: Option<Corners>,
    /// `-1` for a picture that is not moving.
    pub frames_remaining: i32,
    /// The rank the picture was shown at here. Game.exe holds the
    /// showing event's caller line there, which nothing reads back.
    pub show_order: i32,
    /// Whether any target half differs from its start half (position,
    /// opacity, zoom, angle, corners). The pairs are unverified against a
    /// moving picture; for a settled one they are equal.
    pub halves_differ: bool,
    /// How the picture is composited.
    pub blend: BlendMode,
    /// Which point of the picture sits at its position.
    pub anchor: Anchor,
    /// (in the `0x7D` layout): the picture is drawn in map coordinates, so its
    /// position is a world position.
    pub link_to_scroll: bool,
    /// The Red, Green and Blue tint percentages, `0..=200` (100 is untinted).
    pub color: [i32; 3],
    /// Clipped by the screen mask (never in the `0x7D` layout).
    pub masked: bool,
    /// The automatic pattern switch the picture was saved running (on).
    pub auto_pattern: Option<AutoPatternState>,
    /// The "Shift" offset the picture was saved with, settled or still easing.
    pub shift: ShiftState,
}

impl NativePicture {
    /// The picture of a stream: the first of each pair of values is the
    /// target, the second the start; the pairs are unverified, so a restore
    /// takes the target and [`Self::halves_differ`] says when they disagree.
    pub(crate) fn from_stream(picture: &Picture, encoding: WolfEncoding) -> Self {
        let [x, y, x_start, y_start] = picture.position;
        let [zoom_w, zoom_h, zoom_w_start, zoom_h_start] = picture.zoom;
        // Corners: X ×4, Y ×4 target, then X ×4, Y ×4 start.
        let [
            tx0,
            tx1,
            tx2,
            tx3,
            ty0,
            ty1,
            ty2,
            ty3,
            sx0,
            sx1,
            sx2,
            sx3,
            sy0,
            sy1,
            sy2,
            sy3,
        ] = picture.corners;
        let transform = picture.transform != 0;
        let target: Corners = [(tx0, ty0), (tx1, ty1), (tx2, ty2), (tx3, ty3)];
        let start: Corners = [(sx0, sy0), (sx1, sy1), (sx2, sy2), (sx3, sy3)];
        Self {
            id: picture.id,
            erased: picture.is_erased(),
            is_text: picture.is_text != 0,
            is_window: picture.is_window != 0,
            text: picture.text.text(encoding),
            window_size: picture.window_size,
            pattern: picture.pattern,
            opacity: picture.opacity,
            position: (x, y),
            zoom: (zoom_w, zoom_h),
            angle: picture.angle,
            z_order: picture.z_order,
            free_transform: transform.then_some(target),
            frames_remaining: picture.frames_remaining,
            show_order: picture.show_order().unwrap_or(0),
            halves_differ: (x, y) != (x_start, y_start)
                || picture.opacity != picture.opacity_start
                || (zoom_w, zoom_h) != (zoom_w_start, zoom_h_start)
                || picture.angle != picture.angle_start
                || (transform && target != start),
            blend: BlendMode::from_code(picture.word_1f8).unwrap_or_default(),
            anchor: Anchor::from_code(i32::from(picture.anchor_code())).unwrap_or_default(),
            link_to_scroll: picture.link_to_scroll(),
            color: picture.rgb_color(),
            masked: picture.mask_flag(),
            auto_pattern: picture.auto_pattern(),
            shift: picture.shift(),
        }
    }

    /// Whether the picture was moving when the save was made.
    pub fn is_moving(&self) -> bool {
        self.frames_remaining != IDLE_FRAMES
    }

    /// The picture as a load puts it back: at its target, idle, with the
    /// stream's anchor, blend and color. A free transform only applies to a file picture.
    pub fn restored(&self) -> RestoredPicture {
        let source = if self.is_text {
            PictureSource::Text(expand(&self.text, |_, _| None))
        } else if self.is_window {
            PictureSource::Window {
                file: self.text.clone(),
                width: self.window_size.0,
                height: self.window_size.1,
            }
        } else {
            PictureSource::File(self.text.clone())
        };
        let free_transform = self
            .free_transform
            .filter(|_| matches!(source, PictureSource::File(_)));
        // A file picture's sheet divisions share the window-size slot.
        let divisions = if matches!(source, PictureSource::File(_)) {
            let (across, down) = self.window_size;
            (
                u32::try_from(across.max(1)).unwrap_or(1),
                u32::try_from(down.max(1)).unwrap_or(1),
            )
        } else {
            PictureTraits::default().divisions
        };
        RestoredPicture {
            id: self.id,
            source,
            pattern: self.pattern,
            look: PictureLook {
                x: self.position.0,
                y: self.position.1,
                opacity: self.opacity.clamp(0, 255),
                zoom_width: self.zoom.0,
                zoom_height: self.zoom.1,
                angle: self.angle,
                color: self.color,
                free_transform,
            },
            z_order: self.z_order,
            show_order: self.show_order,
            traits: PictureTraits {
                anchor: self.anchor,
                blend: self.blend,
                link_to_scroll: self.link_to_scroll,
                divisions,
            },
            auto_pattern: self.auto_pattern,
            shift: self.shift,
        }
    }
}

/// Of a picture that is not moving.
pub(super) const IDLE_FRAMES: i32 = -1;

/// The tail of the state stream: the pictures, the screen-mask history of the record list
/// after them, and the changeable database (CDB).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTail {
    /// The pictures, in slot order.
    pub pictures: Vec<NativePicture>,
    /// The screen-mask history, empty without a mask screen (and in a save older than the
    /// list, below `0x93`).
    pub mask: Vec<MaskRecord>,
    /// One record per CDB type, in the `CDataBase.dat` layout: the index
    /// infos say which fields are numbers and which are strings, the rows
    /// hold the values at the time of the save.
    pub cdb: Vec<DbTypeDat>,
    /// Bytes after the closing zero: the container's `0x19` in every save we
    /// have.
    pub unread: usize,
}

impl NativeTail {
    /// How many pictures were moving when the save was made.
    pub fn moving_pictures(&self) -> usize {
        self.pictures.iter().filter(|p| p.is_moving()).count()
    }

    /// The value slot of CDB cell `type_index`, `row` and `field` (an index
    /// into the type's field list), if the save holds that row and field.
    pub(super) fn cdb_cell(&self, cell: DbRef) -> Option<(DbValueIndex, &DbRawDataRow)> {
        let ty = self.cdb.get(usize::try_from(cell.type_index).ok()?)?;
        let info = *ty
            .index_infos
            .get(usize::try_from(cell.field_index).ok()?)?;
        let row = ty.rows.get(usize::try_from(cell.data_index).ok()?)?;
        Some((DbValueIndex::from_index_info(info), row))
    }

    /// The number in a CDB cell; `None` for a cell that is out of range or
    /// holds a string.
    pub fn cdb_int(&self, cell: DbRef) -> Option<i32> {
        match self.cdb_cell(cell)? {
            (DbValueIndex::Int(slot), row) => row.int_values.get(slot).copied(),
            _ => None,
        }
    }

    /// The text in a CDB cell; `None` for a cell that is out of range or
    /// holds a number.
    pub fn cdb_string(&self, cell: DbRef) -> Option<String> {
        match self.cdb_cell(cell)? {
            (DbValueIndex::String(slot), row) => {
                row.string_values.get(slot).map(|s| s.as_str().to_owned())
            }
            _ => None,
        }
    }
}

/// A numpad direction (1..9) from a state stream's `i16`; 0 for any other value.
pub(crate) fn numpad(direction: i16) -> u8 {
    u8::try_from(direction)
        .ok()
        .filter(|d| (1..=9).contains(d))
        .unwrap_or(0)
}

/// `bytes` (without a terminator) as text in `encoding`.
pub(super) fn decode_text(bytes: &[u8], encoding: WolfEncoding) -> String {
    match encoding {
        WolfEncoding::ShiftJis => decode_shift_jis(bytes),
        WolfEncoding::Utf8 => WolfString::decode(bytes, WolfEncoding::Utf8).0,
    }
}

/// The `i16` at `at` of the character's counter run; 0 when the run is short.
fn counter(c: &Character, at: usize) -> i16 {
    c.raw_counters
        .bytes
        .get(at..)
        .and_then(|b| b.first_chunk())
        .map_or(0, |b| i16::from_le_bytes(*b))
}

/// [`NativeCharacter::forced_route`]. The `0x7D` layout's flag is not read.
fn forced_route(layout: StateLayout, c: &Character) -> Option<SavedRoute> {
    let flagged = c.raw_4e_56_57.bytes.get(FORCED_FLAG_AT) == Some(&1);
    if layout == StateLayout::Version200 || !flagged {
        return None;
    }
    Some(SavedRoute {
        route: MovementRoute::from_record(&c.route_7c.bytes).ok()?,
        index: usize::try_from(counter(c, ROUTE_INDEX_AT)).unwrap_or(0),
    })
}
