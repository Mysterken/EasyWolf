//! The decoded state stream of a Game.exe save as a typed, lossless tree.
//!
//! [`NativeStream::parse`] reads the whole stream in the layout the header
//! record's version magic picks ([`StateLayout`]); [`NativeStream::write`]
//! gives the same bytes back. A field the spec names is typed. Every other
//! field is kept as the bytes the stream holds ([`Raw`]), at its place and
//! named by its object offset (`+0x...`), so a later decode replaces one
//! `Raw` by typed fields without touching the rest. The stream carries no
//! tags, so one description of its order serves both ways: the parse below
//! is the only walker of the layouts, and `native_state` / `native_tail` of
//! [`crate::save::NativeSave`] are projections of it.
//!
//! Strings are kept as stored ([`RawText`]: the bytes of the game's text
//! encoding, the terminator among them), so a round trip needs no encoding
//! and loses nothing.

use wolf_parsers::database::{
    DATABASE_STRING_INDICATOR, DATABASE_TYPE_SEPARATOR, DbRawDataRow, DbTypeDat, FIELD_STRING_BASE,
    MAX_FIELDS, MAX_ROWS,
};
use wolf_parsers::text::{WolfEncoding, WolfString, encode_shift_jis};

use crate::native_fresh_templates::{V200_SYSTEM, V224_SYSTEM, V300_SYSTEM, V300_UTF8_SYSTEM};
use crate::save::{BgmLevels, SYSTEM_PLAY_TIME, StateError, StateLayout};
use crate::screen::MapZoom;
use crate::system_info::{
    SYSTEM_FOLLOWER_SPACING, SYSTEM_KEY_REPEAT_FIRST, SYSTEM_KEY_REPEAT_NEXT,
};

/// The hero's character id in the state stream.
const HERO_ID: i32 = -2;

/// The first follower's id; the next ones count down from it.
const FOLLOWER_FIRST_ID: i32 = -3;

/// The byte between the picture section and the changeable database.
const TAIL_MARKER: u8 = 0x6f;

/// The count a character writes before its integer maps (§C row 26).
const CHARACTER_INT_MAPS: i32 = 4;

/// How many followers follow the hero.
const FRESH_FOLLOWERS: i32 = 5;

/// The number a fresh stream's variable block starts with (the random draw's
/// result in every save of a game at its first frame).
const FRESH_TOKEN: i32 = 0x2eea_2b64;

/// The length of the vector of a fresh hero block, all zeros.
const FRESH_VECTOR_128: u32 = 100;

/// The auto-tile chip names of a map record.
const AUTOTILE_CHIPS: usize = 31;

/// The byte after the closing zero of every Game.exe save.
const CONTAINER_TRAILER: u8 = 0x19;

/// The trailing flag of a character in the `0x9E` and `0xA0` layouts: set,
/// and none of the uninitialized memory a saved game's flag block holds in
/// the words after it.
const FRESH_FLAG_BLOCK: [u8; 33] = [
    1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0,
    0,
];

/// The names of the runs of a character, shared by the reader and the
/// builder of [`crate::native_characters`].
pub(crate) mod names {
    pub const C0_BA: &str = "+0xc0 +0xba";
    pub const GETTERS: &str = "virtual getters vtbl[+8] vtbl[+4]";
    pub const TILE: &str = "+0x44";
    pub const OPACITY: &str = "+0x48 +0x4a";
    pub const PATTERN: &str = "+0x4e +0x56 +0x57";
    pub const ROUTE_7C: &str = "+0x7c route";
    pub const ROUTE_90: &str = "+0x90 route";
    pub const COUNTERS: &str = "+0x5c +0x5e +0x62 +0x60 +0xa4 +0xa6 +0xaa +0xab +0xac";
    pub const VECTOR_C4: &str = "+0xc4 vector";
    pub const A8_WORDS: &str = "+0xa8 +0xa9 +0x100 +0x104 +0x108 +0x10c +0xb0 +0x134 +0x140 +0x13c";
    pub const STRINGS_08: &str = "+0x08 string table";
    pub const W144_50: &str = "+0x144 +0x150 +0x158 +0x15c +0x148 +0x50";
    pub const MAPS_1A4: &str = "+0x1a4 four integer maps";
    pub const W78: &str = "+0x78";
    pub const INTERPRETER: &str = "page and interpreter words";
    pub const W11C: &str = "+0x11c first word";
    pub const FLAG_D8: &str = "trailing flag +0xd8 … +0xf4";

    // The runs of a `0x7D` character, whose object has other offsets.
    pub const MF_C4_BE: &str = "+0xc4 +0xbe";
    pub const MF_W24: &str = "+0x24";
    pub const MF_W44_46: &str = "+0x44 +0x46";
    pub const MF_W4A_50_51: &str = "+0x4a +0x50 +0x51";
    pub const MF_COUNTERS: &str = "+0x56 +0x58 +0x5c +0x5a +0xa8 +0xaa +0xae +0xaf +0xb0";
    pub const MF_VECTOR_C8: &str = "+0xc8 vector";
    pub const MF_TAIL: &str = "+0xac +0xad +0x108 … +0x114 +0xb4";
}

/// The layer count of a `0x7D` map record, which stores the width and the
/// height only.
const V200_LAYERS: u32 = 3;

/// The auto-tile chip names of a `0x7D` map record (15 from
/// version `0x73` on, 7 before).
const V200_AUTOTILES: usize = 15;

/// The bytes of a `0x7D` picture after its text, the same for
/// every picture we have.
const V200_PICTURE_REST: usize = 275;
/// Where the `0x7D` record's two flag bytes and its transform byte lie in the run after the text.
const V200_FLAGS_AT: usize = 144;
/// Where its eight free-transform corner words (4 X, then 4 Y) lie there.
const V200_CORNERS_AT: usize = 147;

/// A run of the stream no field of the spec names (yet): its bytes as stored,
/// counts and lengths of the run included, and the object offsets that name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raw {
    /// The object offsets (`+0x...`) or the place that name the run.
    pub name: &'static str,
    /// The run's bytes as stored.
    pub bytes: Vec<u8>,
    /// Whether the run holds game text, which reports must not show.
    pub text: bool,
}

/// A string as the stream stores it: the bytes of the game's text encoding,
/// the terminator among them. The length prefix (`u16` or `i32`) belongs to
/// the field, not to the text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawText(pub Vec<u8>);

impl RawText {
    /// `text` in `encoding`, with the terminator.
    pub fn from_text(text: &str, encoding: WolfEncoding) -> Self {
        let mut bytes = match encoding {
            WolfEncoding::ShiftJis => encode_shift_jis(text),
            WolfEncoding::Utf8 => text.as_bytes().to_vec(),
        };
        bytes.push(0);
        Self(bytes)
    }

    /// The text up to the first terminator.
    pub fn text(&self, encoding: WolfEncoding) -> String {
        let text = self.0.split(|&b| b == 0).next().unwrap_or_default();
        WolfString::decode(text, encoding).0
    }
}

/// A run of the stream a report may show: its name, whether it is game text
/// and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// The offsets or place that name the run.
    pub name: &'static str,
    /// Whether the run holds game text.
    pub text: bool,
    /// The run's bytes as stored.
    pub bytes: Vec<u8>,
}

/// What an entry of the header maps is keyed by: the first map by a `u32`,
/// the second by a name alone, with no key before it (write path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderKey {
    /// A map keyed by a `u32`.
    Key(u32),
    /// A map keyed by a name alone.
    Name(RawText),
}

/// One entry of the two maps of vectors that open the stream (§A).
/// Empty in every save we have, so the byte order is verified by
/// the code only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderEntry {
    /// What the entry is keyed by.
    pub key: HeaderKey,
    /// `u16` groups of `u16` n, n words.
    pub groups: Vec<Vec<i32>>,
}

/// §A: the map keyed by a number and the map keyed by a name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeaderMaps {
    /// The entries of the map keyed by a number.
    pub by_key: Vec<HeaderEntry>,
    /// The entries of the map keyed by a name.
    pub by_name: Vec<HeaderEntry>,
}

/// A character object (§C): a map event, the hero or a follower.
/// The fields after the first three rows are named by their object offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    /// A map event's ID, `-2` for the hero, `-3..=-7` for the followers.
    pub id: i32,
    /// The position in half tiles.
    pub half_tile: (i32, i32),
    /// (`i32`), (`u8`).
    pub raw_c0_ba: Raw,
    /// The two virtual getter results; empty in the `0x9B` layout.
    pub raw_getters: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_44: Raw,
    /// The graphic file name (`CharaChip/…png`), `u16` length.
    pub graphic: RawText,
    /// (opacity),.
    pub raw_48_4a: Raw,
    /// The facing, numpad 1..9.
    pub direction: i16,
    /// Kept as read; the meaning is not known.
    pub raw_4e_56_57: Raw,
    /// Move route A, with its command count and commands.
    pub route_7c: Raw,
    /// Move route B.
    pub route_90: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_counters: Raw,
    /// The vector, with its count.
    pub raw_c4: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_a8_words: Raw,
    /// The string table, with its `i16` count.
    pub strings_08: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_144_50: Raw,
    /// The four integer maps (…), with their leading `4`.
    pub maps_1a4: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_78: Raw,
    /// The kind (in the `0x9B` layout); 1 adds the six
    /// words of [`Self::raw_interpreter`].
    pub kind: i32,
    /// The owning event's page and interpreter position; empty unless
    /// [`Self::kind`] is 1.
    pub raw_interpreter: Raw,
    /// The first word of the vector.
    pub raw_11c: Raw,
    /// The trailing flag and, when set,; empty in the `0x9B`
    /// layout.
    pub raw_flag_d8: Raw,
}

impl Character {
    /// The hero or a follower of a game that has never been saved
    /// ([`NativeStream::fresh`]): at the origin, facing 2, with no graphic.
    /// Every row is the value all the slot saves of the three builds share;
    /// `pattern` is (the hero's and the followers' differ)
    /// and `flag_block` the trailing flag, empty in the `0x9B` layout.
    fn fresh(
        id: i32,
        layout: StateLayout,
        encoding: WolfEncoding,
        pattern: [u8; 4],
        flag_block: &[u8],
    ) -> Self {
        let raw = |name, bytes: &[u8]| Raw {
            name,
            bytes: bytes.to_vec(),
            text: false,
        };
        // A move route at rest: the default settings, no commands.
        const ROUTE: [u8; 10] = [3, 3, 3, 0, 3, 2, 0, 0, 0, 0];
        let graphic = RawText::from_text("", encoding);
        // `i16` count 1: key 0 and the graphic's name, which is empty.
        let mut strings_08 = vec![1, 0, 0, 0, 0, 0];
        strings_08.extend(
            u16::try_from(graphic.0.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        strings_08.extend(&graphic.0);
        Self {
            id,
            half_tile: (0, 0),
            raw_c0_ba: raw(names::C0_BA, &[0; 5]),
            raw_getters: raw(
                names::GETTERS,
                if layout.has_extended_characters() {
                    &[0; 8]
                } else {
                    &[]
                },
            ),
            raw_44: raw(names::TILE, &[0xff; 4]),
            graphic,
            raw_48_4a: raw(names::OPACITY, &[0xff, 0, 0, 0]),
            direction: 2,
            raw_4e_56_57: raw(names::PATTERN, &pattern),
            route_7c: raw(names::ROUTE_7C, &ROUTE),
            route_90: raw(names::ROUTE_90, &ROUTE),
            raw_counters: raw(
                names::COUNTERS,
                &[0, 0, 3, 0, 6, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            raw_c4: raw(names::VECTOR_C4, &[0; 4]),
            raw_a8_words: raw(
                names::A8_WORDS,
                &[
                    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
                    0, 0, 0, 0, 0, 0, 0, 0,
                ],
            ),
            strings_08: Raw {
                name: names::STRINGS_08,
                bytes: strings_08,
                text: true,
            },
            raw_144_50: raw(
                names::W144_50,
                &[
                    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
                ],
            ),
            // The leading 4, then the four integer maps, each empty.
            maps_1a4: raw(
                names::MAPS_1A4,
                &[4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            raw_78: raw(names::W78, &[0; 4]),
            kind: 0,
            raw_interpreter: raw(names::INTERPRETER, &[]),
            raw_11c: raw(names::W11C, &[0; 4]),
            raw_flag_d8: raw(names::FLAG_D8, flag_block),
        }
    }

    /// The hero or a follower of a `0x7D` game that has never been saved: the
    /// rows [`Self::fresh`] sets, in the shorter record of that build. Every
    /// run is the value the party has in the owner's `System.sav`, but for
    /// the erased flag, which that file holds uninitialized memory in.
    fn fresh_v200(id: i32, encoding: WolfEncoding, pattern: [u8; 4]) -> Self {
        let raw = |name, bytes: &[u8]| Raw {
            name,
            bytes: bytes.to_vec(),
            text: false,
        };
        // A move route at rest: the default settings, no commands.
        const ROUTE: [u8; 10] = [3, 3, 3, 0, 3, 2, 0, 0, 0, 0];
        // The original is 1 and is 2, the rest of the run zero.
        const TAIL: [u8; 22] = [
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0,
        ];
        Self {
            id,
            half_tile: (0, 0),
            raw_c0_ba: raw(names::MF_C4_BE, &[0; 5]),
            raw_getters: raw(names::GETTERS, &[]),
            raw_44: raw(names::MF_W24, &[0xff; 4]),
            graphic: RawText::from_text("", encoding),
            raw_48_4a: raw(names::MF_W44_46, &[0xff, 0, 0, 0]),
            direction: 2,
            raw_4e_56_57: raw(names::MF_W4A_50_51, &pattern),
            route_7c: raw(names::ROUTE_7C, &ROUTE),
            route_90: raw(names::ROUTE_90, &ROUTE),
            raw_counters: raw(
                names::MF_COUNTERS,
                &[0, 0, 3, 0, 6, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            raw_c4: raw(names::MF_VECTOR_C8, &[0; 4]),
            raw_a8_words: raw(names::MF_TAIL, &TAIL),
            strings_08: raw(names::STRINGS_08, &[]),
            raw_144_50: raw(names::W144_50, &[]),
            maps_1a4: raw(names::MAPS_1A4, &[]),
            raw_78: raw(names::W78, &[]),
            kind: 0,
            raw_interpreter: raw(names::INTERPRETER, &[]),
            raw_11c: raw(names::W11C, &[]),
            raw_flag_d8: raw(names::FLAG_D8, &[]),
        }
    }

    /// Whether the character stands where a save does not change it: no move
    /// route and no running page.
    pub fn at_rest(&self) -> bool {
        let routes_empty = |route: &Raw| route.bytes.get(6..10) == Some(&[0, 0, 0, 0][..]);
        routes_empty(&self.route_7c) && routes_empty(&self.route_90) && self.kind != 1
    }

    /// The runs of the character in stream order, for a report.
    pub fn pieces(&self) -> Vec<Piece> {
        pieces(|w| self.write(w))
    }

    /// The character as a `0x7D` stream stores it, the shorter
    /// record of that build: its runs sit in the fields of the later layouts
    /// that hold the same object members, the fields of what the later builds
    /// added are empty, and there is no kind word.
    fn write_0x7d(&self, w: &mut StreamWriter) {
        w.mark("id", false, |w| w.i32(self.id));
        w.mark("half-tile x", false, |w| w.i32(self.half_tile.0));
        w.mark("half-tile y", false, |w| w.i32(self.half_tile.1));
        w.raw(&self.raw_c0_ba);
        w.raw(&self.raw_44);
        w.mark("graphic", true, |w| w.text16(&self.graphic));
        w.raw(&self.raw_48_4a);
        w.mark("direction", false, |w| w.i16(self.direction));
        w.raw(&self.raw_4e_56_57);
        w.raw(&self.route_7c);
        w.raw(&self.route_90);
        w.raw(&self.raw_counters);
        w.raw(&self.raw_c4);
        w.raw(&self.raw_a8_words);
    }

    fn write(&self, w: &mut StreamWriter) {
        w.mark("id", false, |w| w.i32(self.id));
        w.mark("half-tile x", false, |w| w.i32(self.half_tile.0));
        w.mark("half-tile y", false, |w| w.i32(self.half_tile.1));
        w.raw(&self.raw_c0_ba);
        w.raw(&self.raw_getters);
        w.raw(&self.raw_44);
        w.mark("graphic", true, |w| w.text16(&self.graphic));
        w.raw(&self.raw_48_4a);
        w.mark("direction", false, |w| w.i16(self.direction));
        w.raw(&self.raw_4e_56_57);
        w.raw(&self.route_7c);
        w.raw(&self.route_90);
        w.raw(&self.raw_counters);
        w.raw(&self.raw_c4);
        w.raw(&self.raw_a8_words);
        w.raw(&self.strings_08);
        w.raw(&self.raw_144_50);
        w.raw(&self.maps_1a4);
        w.raw(&self.raw_78);
        w.mark("kind", false, |w| w.i32(self.kind));
        w.raw(&self.raw_interpreter);
        w.raw(&self.raw_11c);
        w.raw(&self.raw_flag_d8);
    }
}

/// What follows a map event in the later builds: a flag, and with it the
/// event's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventTail {
    /// The flag byte that precedes the name.
    pub flag: u8,
    /// `u16` length and bytes; empty when [`Self::flag`] is 0.
    pub name: RawText,
}

/// A map event and its tail (`None` in the `0x9B` layout).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEvent {
    /// The character object of the event.
    pub character: Character,
    /// The tail, `None` in layouts without one.
    pub tail: Option<EventTail>,
}

/// The map record (§B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapRecord {
    /// The map's ID.
    pub id: i32,
    /// The screen scroll in quarter pixels.
    pub camera: (i32, i32),
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    /// Layer, then x, then y; `100000` is empty. Empty when
    /// [`Self::tiles_from_map_file`].
    pub tiles: Vec<i32>,
    /// The stream holds one `-1` word and no tiles, which tells the reader to take the tiles from
    /// the map file. Game.exe never writes it.
    pub tiles_from_map_file: bool,
    /// The tileset base chip name.
    pub tileset_chip: RawText,
    /// The 31 auto-tile chip names.
    pub autotile_chips: Vec<RawText>,
    /// The tile tag table.
    pub tag_table: Vec<i32>,
    /// The map's events, in stream order.
    pub events: Vec<MapEvent>,
    /// The 11 `i32`.
    pub raw_1eb0: Raw,
    /// The vector, with its count.
    pub raw_1e98: Raw,
}

/// Where the route instruction pointer sits in [`Character::raw_counters`], which starts: after the four words.
pub const ROUTE_INDEX_AT: usize = 8;

/// Where the move speed sits in [`Character::raw_counters`]: the second of its first four
/// words, after the move type.
pub const MOVE_SPEED_AT: usize = 2;

/// The 11 words and the vector that close the map record of a `0x7D` stream.
const V200_WORDS_RUN: &str = "+0x8ec … +0x914";
const V200_VECTOR_RUN: &str = "+0x8cc vector";

/// The system record of a `0x7D` stream, which is kept whole.
pub(crate) const V200_SYSTEM_RUN: &str = "0x7D system record (+0x8a8 … +0xb04)";
/// Where the play time sits in that record: the `u32`, after the two bytes. Whole seconds, system variable 29 (the shown "H:MM" is the game's
/// common event dividing it).
pub(crate) const V200_PLAY_SECONDS_AT: usize = 2;
/// Where the fog sits in that record: five `i32` from byte 110, read from
/// real saves as system variables 61 (number), 62 and 63 (speeds), 64 (blend) and 65 (opacity).
/// The loader that assigns them was not read.
pub(crate) const V200_FOG_AT: usize = 110;
/// The system variables of those five words, in order.
pub(crate) const V200_FOG_VARIABLES: [u32; 5] = [61, 62, 63, 64, 65];
/// Where the message and choice window positions sit in that record: four `i32` from byte 30
/// (the stream leaves out the padding after the two bytes),
/// system variables 1 and 2 "Message Window X / Y" and 3 and 4 "Choice Window X / Y". Owner saves
/// of a reference game hold the game's own values (10, 432, 310 and 360); a game that places its
/// windows by a common event (one sets Y once, in its opening) is restored with them.
pub(crate) const V200_WINDOW_AT: usize = 30;
/// The system variables of those four words, in order.
pub(crate) const V200_WINDOW_VARIABLES: [u32; 4] = [1, 2, 3, 4];
/// Where the key repeat's first wait sits in that record: an `i32` at byte 133, system
/// variable 15.
pub(crate) const V200_KEY_REPEAT_FIRST_AT: usize = 133;
/// Where the key repeat's next wait sits in that record: an `i32` at byte 137, system
/// variable 16.
pub(crate) const V200_KEY_REPEAT_NEXT_AT: usize = 137;
/// What a `0x7D` picture holds after its text.
const V200_PICTURE_RUN: &str = "0x7D picture, after the text";

/// The run of the system block that holds the music levels.
pub(crate) const BGM_LEVELS_RUN: &str = "+0xa58 +0xa5c +0xa60 +0xd90";
/// The run of the system block that holds the active background sound channels: the count, then
/// (channel, number) pairs.
const BGS_NUMBERS_RUN: &str = "+0x8e4 records (key, value)";
/// The run that holds them again: the count, then (channel, text, four words) records.
const BGS_SOUNDS_RUN: &str = "+0x8e4 records (key, str16, 4 words)";
/// The run holding the message window words (§D).
const WINDOW_WORDS_RUN: &str = "+0x0 +0x938 +0x8f0 … +0x910";
/// The run holding the font size word (§D).
const FONT_WORDS_RUN: &str = "+0x93c … +0x95c";
/// The run holding the key repeat, message speed and choice words (§D).
const MESSAGE_WORDS_RUN: &str =
    "+0x970 +0x960 +0x964 +0x968 +0x972 +0x974 +0x980 +0x982 +0x988 +0x98c +0x990 +0x994";

/// The run holding the three master volume words (system variables 100
/// to 102).
const MASTER_VOLUMES_RUN: &str = "+0xa34 +0xa38 +0xa3c";

/// One run of the system block, in stream order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemPart {
    /// A run not decoded further.
    Raw(Raw),
    /// The play time in whole seconds (system variable 29).
    PlayTime(i32),
    /// The play counter, 60 to the second.
    PlayFrames(i32),
    /// The music playing, `u16` length.
    Bgm(RawText),
}

/// How the getter reads a system variable out of the system block.
#[derive(Debug, Clone, Copy)]
enum SystemField {
    /// A `u8` read as a signed byte (`movsx`).
    I8,
    /// A `u16` read as a signed word (`movsx`).
    I16,
    /// A little-endian `i32`.
    I32,
}

impl SystemField {
    /// Writes `value` at `at` of `bytes` as the getter reads it back (a narrow field keeps the
    /// low bits, as Game.exe's setter does); false when the run is too short.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "the narrow fields truncate as Game.exe's setter does"
    )]
    fn write(self, bytes: &mut [u8], at: usize, value: i32) -> bool {
        let (width, le): (usize, [u8; 4]) = match self {
            Self::I8 => (1, i32::from(value as i8).to_le_bytes()),
            Self::I16 => (2, i32::from(value as i16).to_le_bytes()),
            Self::I32 => (4, value.to_le_bytes()),
        };
        match (bytes.get_mut(at..at.saturating_add(width)), le.get(..width)) {
            (Some(slot), Some(value)) if slot.len() == value.len() => {
                slot.copy_from_slice(value);
                true
            }
            _ => false,
        }
    }
}

/// Writes the system variables of `variables` the run `name` holds into `bytes`, each from the
/// value in `held` (a variable the engine never held stays as the run has it). Variable 37 is
/// not in this table: its run is patched on its own.
pub(crate) fn write_system_fields(
    name: &str,
    bytes: &mut [u8],
    held: &std::collections::HashMap<u32, i32>,
) {
    for &(n, run, at, field) in &SYSTEM_FIELDS {
        if run == name
            && let Some(&value) = held.get(&n)
        {
            field.write(bytes, at, value);
        }
    }
}

/// The system variables the system block holds: the variable, the run and
/// the offset in it, and the width. The cases of the getter's switch table
/// give the object offset, the run of §D the place in the stream.
/// Variable 12 is a global, 13 is computed, and the rest are
/// not in the stream.
const SYSTEM_FIELDS: [(u32, &str, usize, SystemField); 22] = [
    (0, WINDOW_WORDS_RUN, 8, SystemField::I32),
    (1, WINDOW_WORDS_RUN, 12, SystemField::I32),
    (2, WINDOW_WORDS_RUN, 16, SystemField::I32),
    (3, WINDOW_WORDS_RUN, 20, SystemField::I32),
    (4, WINDOW_WORDS_RUN, 24, SystemField::I32),
    (5, MESSAGE_WORDS_RUN, 11, SystemField::I16),
    (6, MESSAGE_WORDS_RUN, 13, SystemField::I16),
    (7, WINDOW_WORDS_RUN, 40, SystemField::I32),
    (8, FONT_WORDS_RUN, 0, SystemField::I32),
    (9, MESSAGE_WORDS_RUN, 19, SystemField::I32),
    (10, MESSAGE_WORDS_RUN, 27, SystemField::I32),
    (11, MESSAGE_WORDS_RUN, 23, SystemField::I32),
    (14, MESSAGE_WORDS_RUN, 31, SystemField::I8),
    (15, MESSAGE_WORDS_RUN, 3, SystemField::I32),
    (16, MESSAGE_WORDS_RUN, 7, SystemField::I32),
    (17, WINDOW_WORDS_RUN, 28, SystemField::I32),
    (18, WINDOW_WORDS_RUN, 32, SystemField::I32),
    (19, WINDOW_WORDS_RUN, 36, SystemField::I32),
    (SYSTEM_FOLLOWER_SPACING, "+0x978", 0, SystemField::I16),
    (100, MASTER_VOLUMES_RUN, 0, SystemField::I32),
    (101, MASTER_VOLUMES_RUN, 4, SystemField::I32),
    (102, MASTER_VOLUMES_RUN, 8, SystemField::I32),
];

/// The music of a `0x7D` system record: the `u16`-length text and the volume and
/// pitch the writer puts after it. Owner saves of a v2.x Wolf game hold
/// `BGM/[HMIX]….ogg` with 50 and 100, and an empty text with 100 and 80 once the music stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
struct V200Music {
    /// Where the text's length word starts in the record.
    at: usize,
    text: RawText,
    /// Where the three words start (right after the text).
    words_at: usize,
    volume: i32,
    pitch: i32,
}

impl V200Music {
    fn find(record: &[u8]) -> Option<Self> {
        Self::find_slot(record, 0)
    }

    /// The background sound of a `0x7D` record: the second `u16`-length text with its three
    /// words, right after the music's.
    fn find_bgs(record: &[u8]) -> Option<Self> {
        Self::find_slot(record, 1)
    }

    /// Slot `slot` of the two (text, three words) pairs that start at the music's text.
    fn find_slot(record: &[u8], slot: usize) -> Option<Self> {
        let mut reader = StateReader::new(record, StateLayout::Version200);
        let (rest, _) = reader.v200_system_scan().ok()?;
        let mut at = record.len().checked_sub(rest)?;
        for _ in 0..slot {
            let len = usize::from(u16::from_le_bytes(*record.get(at..)?.first_chunk()?));
            // The text's length word, the text, then the three words.
            at = at.checked_add(2)?.checked_add(len)?.checked_add(12)?;
        }
        let len = usize::from(u16::from_le_bytes(*record.get(at..)?.first_chunk()?));
        let text_at = at.checked_add(2)?;
        let words_at = text_at.checked_add(len)?;
        let (words, _) = record.get(words_at..)?.as_chunks::<4>();
        let [volume, pitch, ..] = words else {
            return None;
        };
        Some(Self {
            at,
            text: RawText(record.get(text_at..words_at)?.to_vec()),
            words_at,
            volume: i32::from_le_bytes(*volume),
            pitch: i32::from_le_bytes(*pitch),
        })
    }

    /// `record` with `file` in place of the text and `levels` (volume, pitch) over the first two
    /// of the three words after it, the third word and the rest as they were. `None` when the
    /// record does not hold the third word.
    fn rewritten(
        &self,
        record: &[u8],
        file: &RawText,
        levels: Option<(i32, i32)>,
    ) -> Option<Vec<u8>> {
        let head = record.get(..self.at)?;
        // The third word and the rest of the record, after the volume and the pitch.
        let tail = record.get(self.words_at.checked_add(8)?..)?;
        if tail.len() < 4 {
            return None;
        }
        let (volume, pitch) = levels.unwrap_or((self.volume, self.pitch));
        let mut bytes = Vec::with_capacity(record.len().saturating_add(file.0.len()));
        bytes.extend_from_slice(head);
        bytes.extend_from_slice(
            &u16::try_from(file.0.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        bytes.extend_from_slice(file.0.get(..usize::from(u16::MAX)).unwrap_or(&file.0));
        bytes.extend_from_slice(&volume.to_le_bytes());
        bytes.extend_from_slice(&pitch.to_le_bytes());
        bytes.extend_from_slice(tail);
        Some(bytes)
    }
}

/// Where system variable 37 (an `i16`) sits in a `0x7D` system record, `None` when the
/// record does not walk.
pub(crate) fn v200_follower_spacing_at(record: &[u8]) -> Option<usize> {
    let mut reader = StateReader::new(record, StateLayout::Version200);
    let (_, rest) = reader.v200_system_scan().ok()?;
    record.len().checked_sub(rest)
}

/// The `count` words that start at byte `at` of `bytes`, `None` unless all of them lie inside.
pub(crate) fn word_run(bytes: &[u8], at: usize, count: usize) -> Option<&[[u8; 4]]> {
    let end = count.checked_mul(4)?.checked_add(at)?;
    Some(bytes.get(at..end)?.as_chunks::<4>().0)
}

/// [`word_run`] to write through.
pub(crate) fn word_run_mut(bytes: &mut [u8], at: usize, count: usize) -> Option<&mut [[u8; 4]]> {
    let end = count.checked_mul(4)?.checked_add(at)?;
    Some(bytes.get_mut(at..end)?.as_chunks_mut::<4>().0)
}

/// A background sound playing on one channel, as the system block stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgsChannelState {
    /// The channel number.
    pub channel: i32,
    /// The sound file, in the stream's text encoding.
    pub file: RawText,
    /// The number kept for the channel in the first table (a list row, or the stream's -1 or
    /// -3 for none); -1 for a layout that has no such table.
    pub number: i32,
    /// Percent.
    pub volume: i32,
    /// Percent.
    pub pitch: i32,
    /// -255..=255.
    pub pan: i32,
    /// The record's last word, not decoded.
    pub extra: i32,
}

/// The little-endian `i32` at `at` of `bytes`.
fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The (channel, number) pairs of [`BGS_NUMBERS_RUN`]; `None` when the run is cut short.
fn read_bgs_numbers(bytes: &[u8]) -> Option<Vec<(i32, i32)>> {
    let count = usize::try_from(i32_at(bytes, 0)?).ok()?;
    (0..count)
        .map(|n| {
            let at = n.checked_mul(8)?.checked_add(4)?;
            Some((i32_at(bytes, at)?, i32_at(bytes, at.checked_add(4)?)?))
        })
        .collect()
}

/// The channels of [`BGS_SOUNDS_RUN`], their number left at -1; `None` when the run is cut short.
fn read_bgs_sounds(bytes: &[u8]) -> Option<Vec<BgsChannelState>> {
    let count = usize::try_from(i32_at(bytes, 0)?).ok()?;
    let mut at = 4_usize;
    let mut channels = Vec::new();
    for _ in 0..count {
        let channel = i32_at(bytes, at)?;
        at = at.checked_add(4)?;
        let len = usize::from(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
        at = at.checked_add(2)?;
        let end = at.checked_add(len)?;
        let file = RawText(bytes.get(at..end)?.to_vec());
        at = end;
        let word = |n: usize| i32_at(bytes, at.checked_add(n.checked_mul(4)?)?);
        channels.push(BgsChannelState {
            channel,
            file,
            number: -1,
            volume: word(0)?,
            pitch: word(1)?,
            pan: word(2)?,
            extra: word(3)?,
        });
        at = at.checked_add(16)?;
    }
    Some(channels)
}

/// [`BGS_NUMBERS_RUN`] for `channels`.
fn write_bgs_numbers(channels: &[BgsChannelState]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(
        &i32::try_from(channels.len())
            .unwrap_or(i32::MAX)
            .to_le_bytes(),
    );
    for channel in channels {
        bytes.extend_from_slice(&channel.channel.to_le_bytes());
        bytes.extend_from_slice(&channel.number.to_le_bytes());
    }
    bytes
}

/// [`BGS_SOUNDS_RUN`] for `channels`.
fn write_bgs_sounds(channels: &[BgsChannelState]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(
        &i32::try_from(channels.len())
            .unwrap_or(i32::MAX)
            .to_le_bytes(),
    );
    for channel in channels {
        bytes.extend_from_slice(&channel.channel.to_le_bytes());
        let file = channel
            .file
            .0
            .get(..usize::from(u16::MAX))
            .unwrap_or(&channel.file.0);
        bytes.extend_from_slice(&u16::try_from(file.len()).unwrap_or(u16::MAX).to_le_bytes());
        bytes.extend_from_slice(file);
        for word in [channel.volume, channel.pitch, channel.pan, channel.extra] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    bytes
}

/// The system block (§D).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemBlock {
    /// The runs of the block, in stream order.
    pub parts: Vec<SystemPart>,
}

impl SystemBlock {
    /// The play time in seconds (the `u32` in the `0x7D` record).
    pub fn play_seconds(&self) -> Option<i32> {
        self.parts.iter().find_map(|part| match part {
            SystemPart::PlayTime(seconds) => Some(*seconds),
            SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => {
                word_run(&raw.bytes, V200_PLAY_SECONDS_AT, 1)?
                    .first()
                    .copied()
                    .map(i32::from_le_bytes)
            }
            _ => None,
        })
    }

    /// The play counter.
    pub fn play_frames(&self) -> Option<i32> {
        self.parts.iter().find_map(|part| match part {
            SystemPart::PlayFrames(frames) => Some(*frames),
            _ => None,
        })
    }

    /// The system variables the block holds (the message window, the choice
    /// window, the key repeat and the like), as (variable, value) pairs in
    /// variable order. A variable whose run is missing or short is left out.
    pub fn system_variables(&self) -> Vec<(u32, i32)> {
        let run = |name: &str| {
            self.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if raw.name == name => Some(raw.bytes.as_slice()),
                _ => None,
            })
        };
        let mut variables: Vec<(u32, i32)> = SYSTEM_FIELDS
            .iter()
            .filter_map(|&(n, name, at, field)| {
                let bytes = run(name)?;
                let value = match field {
                    SystemField::I8 => i32::from(i8::from_le_bytes([*bytes.get(at)?])),
                    SystemField::I16 => {
                        i32::from(i16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
                    }
                    SystemField::I32 => i32::from_le_bytes(*bytes.get(at..)?.first_chunk()?),
                };
                Some((n, value))
            })
            .collect();
        // The fog of a `0x7D` record: all five words or none.
        if let Some(words) = run(V200_SYSTEM_RUN)
            .and_then(|bytes| word_run(bytes, V200_FOG_AT, V200_FOG_VARIABLES.len()))
        {
            for (n, word) in V200_FOG_VARIABLES.into_iter().zip(words) {
                variables.push((n, i32::from_le_bytes(*word)));
            }
        }
        // System variable 37 of a `0x7D` record, the `i16`.
        if let Some(bytes) = run(V200_SYSTEM_RUN)
            && let Some(at) = v200_follower_spacing_at(bytes)
            && let Some(word) = bytes.get(at..).and_then(|b| b.first_chunk())
        {
            variables.push((
                SYSTEM_FOLLOWER_SPACING,
                i32::from(i16::from_le_bytes(*word)),
            ));
        }
        // The key repeat's waits of a `0x7D` record (variables 15 and 16).
        if let Some(bytes) = run(V200_SYSTEM_RUN) {
            for (n, at) in [
                (SYSTEM_KEY_REPEAT_FIRST, V200_KEY_REPEAT_FIRST_AT),
                (SYSTEM_KEY_REPEAT_NEXT, V200_KEY_REPEAT_NEXT_AT),
            ] {
                if let Some(word) = bytes.get(at..).and_then(|b| b.first_chunk()) {
                    variables.push((n, i32::from_le_bytes(*word)));
                }
            }
        }
        // The window positions of a `0x7D` record.
        if let Some(words) = run(V200_SYSTEM_RUN)
            .and_then(|bytes| word_run(bytes, V200_WINDOW_AT, V200_WINDOW_VARIABLES.len()))
        {
            for (n, word) in V200_WINDOW_VARIABLES.into_iter().zip(words) {
                variables.push((n, i32::from_le_bytes(*word)));
            }
        }
        variables
    }

    /// Writes system variable `n` where the block holds it (the table of
    /// [`Self::system_variables`], the play time, and the fog, window, key repeat and follower
    /// spacing words of a `0x7D` record); false, changing nothing, when the block does not hold
    /// it. A narrow field keeps the low bits of `value`, as Game.exe's setter does.
    pub fn set_system_variable(&mut self, n: u32, value: i32) -> bool {
        if n == SYSTEM_PLAY_TIME {
            for part in &mut self.parts {
                match part {
                    SystemPart::PlayTime(seconds) => {
                        *seconds = value;
                        return true;
                    }
                    SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => {
                        if let Some([word]) = word_run_mut(&mut raw.bytes, V200_PLAY_SECONDS_AT, 1)
                        {
                            *word = value.to_le_bytes();
                            return true;
                        }
                    }
                    _ => {}
                }
            }
            return false;
        }
        let mut written = false;
        for part in &mut self.parts {
            let SystemPart::Raw(raw) = part else {
                continue;
            };
            if raw.name == V200_SYSTEM_RUN {
                let at = V200_FOG_VARIABLES
                    .iter()
                    .position(|&k| k == n)
                    .and_then(|i| V200_FOG_AT.checked_add(i.checked_mul(4)?))
                    .or_else(|| {
                        let i = V200_WINDOW_VARIABLES.iter().position(|&k| k == n)?;
                        V200_WINDOW_AT.checked_add(i.checked_mul(4)?)
                    })
                    .or(match n {
                        SYSTEM_KEY_REPEAT_FIRST => Some(V200_KEY_REPEAT_FIRST_AT),
                        SYSTEM_KEY_REPEAT_NEXT => Some(V200_KEY_REPEAT_NEXT_AT),
                        _ => None,
                    });
                if let Some(at) = at {
                    written |= SystemField::I32.write(&mut raw.bytes, at, value);
                } else if n == SYSTEM_FOLLOWER_SPACING
                    && let Some(at) = v200_follower_spacing_at(&raw.bytes)
                {
                    written |= SystemField::I16.write(&mut raw.bytes, at, value);
                }
            }
            for &(k, name, at, field) in &SYSTEM_FIELDS {
                if k == n && name == raw.name {
                    written |= field.write(&mut raw.bytes, at, value);
                }
            }
        }
        written
    }

    /// The music playing (in a `0x7D` record).
    pub fn bgm(&self) -> Option<RawText> {
        self.parts.iter().find_map(|part| match part {
            SystemPart::Bgm(bgm) => Some(bgm.clone()),
            SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => {
                V200Music::find(&raw.bytes).map(|music| music.text)
            }
            _ => None,
        })
    }

    /// The volume, pitch and pan of the music playing. A `0x7D`
    /// record holds the volume and the pitch and no pan.
    pub fn bgm_levels(&self) -> Option<BgmLevels> {
        if let Some(music) = self.parts.iter().find_map(|part| match part {
            SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => V200Music::find(&raw.bytes),
            _ => None,
        }) {
            return Some(BgmLevels {
                volume: music.volume,
                pitch: music.pitch,
                pan: 0,
            });
        }
        let raw = self.parts.iter().find_map(|part| match part {
            SystemPart::Raw(raw) if raw.name == BGM_LEVELS_RUN => Some(raw),
            _ => None,
        })?;
        let (words, _) = raw.bytes.as_chunks::<4>();
        let word = |n: usize| words.get(n).copied().map(i32::from_le_bytes);
        Some(BgmLevels {
            volume: word(0)?,
            pitch: word(1)?,
            pan: word(3)?,
        })
    }

    /// Writes the music of a `0x7D` record: `file` in place of its text, and `levels` (volume,
    /// pitch) over the first two of the three words after it. The third word and the rest of
    /// the record stay as they are. Does nothing for another layout or a record that does not
    /// walk.
    pub fn set_v200_music(&mut self, file: RawText, levels: Option<(i32, i32)>) {
        for part in &mut self.parts {
            if let SystemPart::Raw(raw) = part
                && raw.name == V200_SYSTEM_RUN
                && let Some(music) = V200Music::find(&raw.bytes)
                && let Some(bytes) = music.rewritten(&raw.bytes, &file, levels)
            {
                raw.bytes = bytes;
                return;
            }
        }
    }

    /// The background sounds playing, by channel. The layouts after `0x7D` hold two paired tables
    /// of the active channels (channel and number;: channel, file, volume,
    /// pitch, pan and one more word); a `0x7D` record holds channel 0 only, as the second
    /// (text, three words) pair after the music, whose pan reads 0. A run that does not walk reads
    /// as no sound.
    pub fn bgs_channels(&self) -> Vec<BgsChannelState> {
        let run = |name: &str| {
            self.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if raw.name == name => Some(raw.bytes.as_slice()),
                _ => None,
            })
        };
        if let Some(record) = run(V200_SYSTEM_RUN) {
            return V200Music::find_bgs(record)
                .filter(|bgs| bgs.text.0.first().is_some_and(|&byte| byte != 0))
                .map(|bgs| BgsChannelState {
                    channel: 0,
                    file: bgs.text,
                    number: -1,
                    volume: bgs.volume,
                    pitch: bgs.pitch,
                    pan: 0,
                    extra: 0,
                })
                .into_iter()
                .collect();
        }
        let numbers = run(BGS_NUMBERS_RUN)
            .and_then(read_bgs_numbers)
            .unwrap_or_default();
        run(BGS_SOUNDS_RUN)
            .and_then(read_bgs_sounds)
            .unwrap_or_default()
            .into_iter()
            .map(|mut channel| {
                channel.number = numbers
                    .iter()
                    .find(|&&(key, _)| key == channel.channel)
                    .map_or(-1, |&(_, number)| number);
                channel
            })
            .collect()
    }

    /// Writes the background sounds playing: both tables of the layouts after `0x7D`, from
    /// `channels`, or channel 0 of a `0x7D` record (its levels stay as they were when it holds no
    /// sound, and its third word always does). Does nothing for a block that holds neither.
    pub fn set_bgs_channels(&mut self, channels: &[BgsChannelState]) {
        for part in &mut self.parts {
            let SystemPart::Raw(raw) = part else {
                continue;
            };
            match raw.name {
                V200_SYSTEM_RUN => {
                    let channel = channels.iter().find(|c| c.channel == 0);
                    if let Some(bgs) = V200Music::find_bgs(&raw.bytes) {
                        let file = channel.map_or_else(|| RawText(vec![0]), |c| c.file.clone());
                        let levels = channel.map(|c| (c.volume, c.pitch));
                        if let Some(bytes) = bgs.rewritten(&raw.bytes, &file, levels) {
                            raw.bytes = bytes;
                        }
                    }
                }
                BGS_NUMBERS_RUN => raw.bytes = write_bgs_numbers(channels),
                BGS_SOUNDS_RUN => raw.bytes = write_bgs_sounds(channels),
                _ => {}
            }
        }
    }

    /// The runs of the block in stream order, for a report.
    pub fn pieces(&self) -> Vec<Piece> {
        pieces(|w| self.write(w))
    }

    fn write(&self, w: &mut StreamWriter) {
        for part in &self.parts {
            match part {
                SystemPart::Raw(raw) => w.raw(raw),
                SystemPart::PlayTime(seconds) => w.mark("+0x8d0", false, |w| w.i32(*seconds)),
                SystemPart::PlayFrames(frames) => w.mark("+0xa00", false, |w| w.i32(*frames)),
                SystemPart::Bgm(bgm) => w.mark("+0xa40", true, |w| w.text16(bgm)),
            }
        }
    }
}

/// The variable block (§E).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableBlock {
    /// The per-save number (a random draw).
    pub token: i32,
    /// Self variables of map events: map id, then event id, then the values of
    /// self variables 0, 1, 2, … (`u8` count each).
    pub map_selves: Vec<Vec<Vec<i32>>>,
    /// The global number banks (`V[100000 * bank + i]`).
    pub banks: Vec<Vec<i32>>,
    /// The global strings.
    pub strings: Vec<RawText>,
    /// The common events' self numbers (`u8` count each).
    pub common_ints: Vec<Vec<i32>>,
    /// The common events' self strings (`u8` count each).
    pub common_strings: Vec<Vec<RawText>>,
    /// The `(i32 key, u8 value)` table at the end; not decoded.
    pub keyed: Vec<(i32, u8)>,
}

/// The hero block (§F).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroBlock {
    /// The hero's character object.
    pub hero: Character,
    /// Ids `-3`, `-4`, ….
    pub followers: Vec<Character>,
    /// Kept as read; the meaning is not known.
    pub raw_251_bc: Raw,
    /// The vector, with its count.
    pub raw_128: Raw,
    /// The pair lists, with their count.
    pub raw_188_194: Raw,
}

/// A picture (the record of "Picture record"; offsets are the Sample build's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Kept as read; the meaning is not known.
    pub id: i32,
    /// Kept as read; the meaning is not known.
    pub raw_310_311_300: Raw,
    /// A text picture (the nonzero byte as stored).
    pub is_text: u8,
    /// A window picture.
    pub is_window: u8,
    /// The file name, or the text: `u16` length, `i32` in the `0xA0` layout.
    pub text: RawText,
    /// X, Y target, then X, Y start.
    pub position: [i32; 4],
    /// Kept as read; the meaning is not known.
    pub window_size: (i32, i32),
    /// The animation pattern.
    pub pattern: i32,
    /// The current opacity.
    pub opacity: i32,
    /// The opacity the fade started from.
    pub opacity_start: i32,
    /// Kept as read; the meaning is not known.
    pub word_1f8: i32,
    /// `-1` for a picture that is not moving.
    pub frames_remaining: i32,
    /// Kept as read; the meaning is not known.
    pub duration: i32,
    /// Width, height target, then start.
    pub zoom: [i32; 4],
    /// The current angle.
    pub angle: i32,
    /// The angle a rotation started from.
    pub angle_start: i32,
    /// The color pair and the effect state of command 290.
    pub raw_240_effects: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_2fe_2ff: Raw,
    /// The free transform flag.
    pub transform: u8,
    /// X ×4, Y ×4 target, then X ×4, Y ×4 start.
    pub corners: [i32; 16],
    /// The 50 effect and shape words.
    pub raw_effects_50: Raw,
    /// The vector of vectors, with its count.
    pub raw_4e0: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_52c_548: Raw,
    /// Kept as read; the meaning is not known.
    pub z_order: i32,
    /// Kept as read; the meaning is not known.
    pub raw_564: Raw,
    /// The trailing flag and its 13 words; empty in the `0x9B` layout.
    pub raw_flag_37c: Raw,
    /// The `0x7D` layout's record after its text, as stored. The decoded fields
    /// (position to corners) are written over it; the rest stays as read.
    /// Empty in the other layouts.
    pub raw_7d_rest: Raw,
}

/// A record of the record list: empty in every save we have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    /// The record's name.
    pub name: RawText,
    /// Three words stored with the record.
    pub words: [i32; 3],
}

/// A row of the changeable database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdbRow {
    /// The integer cells of the row.
    pub ints: Vec<i32>,
    /// The string cells of the row.
    pub strings: Vec<RawText>,
}

/// A type of the changeable database, in the layout of a `CDataBase.dat` type
/// ("Stage D findings").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdbType {
    /// The word that stands where the type's name source is read in a database type.
    pub unknown1: u32,
    /// The string that follows the field count when [`Self::unknown1`] is
    /// [`DATABASE_STRING_INDICATOR`]; not seen in a save.
    pub unknown2: Option<RawText>,
    /// `< 2000`: integer slot `info - 1000`; `>= 2000`: string slot `info - 2000`.
    pub index_infos: Vec<u32>,
    /// The type's rows.
    pub rows: Vec<CdbRow>,
}

impl CdbType {
    /// The type as the database parser decodes it, its strings read in
    /// `encoding`.
    pub fn decode(&self, encoding: WolfEncoding) -> DbTypeDat {
        DbTypeDat {
            name_source: self.unknown1,
            fields_size: u32::try_from(self.index_infos.len()).unwrap_or(u32::MAX),
            index_infos: self.index_infos.clone(),
            rows: self
                .rows
                .iter()
                .map(|row| DbRawDataRow {
                    int_values: row.ints.clone(),
                    string_values: row
                        .strings
                        .iter()
                        .map(|s| WolfString::decode(&s.0, encoding))
                        .collect(),
                })
                .collect(),
        }
    }
}

/// The whole decoded state stream (`NativeSave::state`), section by section in
/// the order of "Top level".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeStream {
    /// The layout the stream was read in.
    pub layout: StateLayout,
    /// The two maps of vectors that open the stream.
    pub header_maps: HeaderMaps,
    /// The map record.
    pub map: MapRecord,
    /// The system block.
    pub system: SystemBlock,
    /// The variable block.
    pub variables: VariableBlock,
    /// The hero block (hero and followers).
    pub hero_block: HeroBlock,
    /// The pictures, in slot order.
    pub pictures: Vec<Picture>,
    /// The record list.
    pub list: Vec<ListEntry>,
    /// One record per CDB type; the marker `0x6f` before and the zero byte
    /// after it are constants.
    pub cdb: Vec<CdbType>,
    /// The bytes after the closing zero: the container's `0x19` in every save
    /// we have.
    pub trailer: Vec<u8>,
}

impl NativeStream {
    /// The stream of a game that has never been saved, for a base to patch: the system block of the
    /// build at its first frame, a sentinel map (id `-1`, which no game map
    /// shares, so the first patch rebuilds the map), the hero and the five
    /// followers at rest, zeroed variable banks, and no pictures or database
    /// types. `encoding` is the game's text encoding, the one every string
    /// of the stream is in.
    ///
    /// `custom_banks` are the capacities the game's system database declares
    /// for the ten variable banks (its types 14 to 23); when it gives at least
    /// ten, the first ten size the banks (a bank holds at least one number),
    /// else the build's own sizes stand.
    ///
    /// # Errors
    ///
    /// [`StateError::Malformed`] if a template of the layout does not read as
    /// the record it stands for.
    #[allow(
        clippy::too_many_lines,
        reason = "one linear construction of a new save's blocks, mostly the per-layout tables and the literal fields of each block"
    )]
    pub fn fresh(
        layout: StateLayout,
        encoding: WolfEncoding,
        custom_banks: Option<&[usize]>,
    ) -> Result<Self, StateError> {
        let (system, mut banks, words_1eb0) = match layout {
            StateLayout::Version200 => (
                V200_SYSTEM,
                vec![49, 4, 1, 1, 1, 1, 1, 1, 2, 49],
                [0, 0, 0, 0, 100, 100, 0, 0, 0, 0, 100],
            ),
            StateLayout::Version300Utf8 => (
                V300_UTF8_SYSTEM,
                vec![999, 1, 1, 1, 1, 1, 1, 1, 1, 1],
                [0, 0, 0, 0, 100, 100, 0, 0, 0, 0, 100],
            ),
            StateLayout::Version224 => (
                V224_SYSTEM,
                vec![18, 4, 5, 4, 1, 1, 1, 1, 1, 10],
                [160, 160, 120, 120, 100, 100, 10, 0, 160, 120, 100],
            ),
            StateLayout::Version300 => (
                V300_SYSTEM,
                vec![18, 4, 5, 4, 1, 1, 1, 1, 1, 10],
                [160, 160, 120, 120, 100, 100, 10, 0, 160, 120, 100],
            ),
        };
        if let Some(declared) = custom_banks.and_then(|banks| banks.first_chunk::<10>()) {
            banks = declared.iter().map(|&n| n.max(1)).collect();
        }
        let v200 = layout == StateLayout::Version200;
        let mut reader = StateReader::new(system, layout);
        let system = if v200 {
            reader.v200_system()?
        } else {
            reader.system_block()?
        };
        if !reader.rest.is_empty() {
            return Err(StateError::Malformed);
        }
        let empty = || RawText::from_text("", encoding);
        let fresh_raw = |name, bytes: Vec<u8>| Raw {
            name,
            bytes,
            text: false,
        };
        let map = MapRecord {
            id: -1,
            camera: (0, 0),
            size: (0, 0, if v200 { V200_LAYERS } else { 0 }),
            tiles: Vec::new(),
            tiles_from_map_file: false,
            tileset_chip: empty(),
            autotile_chips: vec![empty(); if v200 { V200_AUTOTILES } else { AUTOTILE_CHIPS }],
            tag_table: Vec::new(),
            events: Vec::new(),
            raw_1eb0: fresh_raw(
                if v200 {
                    V200_WORDS_RUN
                } else {
                    "+0x1eb0 … +0x1ed8"
                },
                words_1eb0
                    .iter()
                    .flat_map(|w: &i32| w.to_le_bytes())
                    .collect(),
            ),
            raw_1e98: fresh_raw(
                if v200 {
                    V200_VECTOR_RUN
                } else {
                    "+0x1e98 vector"
                },
                vec![0; 4],
            ),
        };
        let flag_block = if layout.has_extended_characters() {
            FRESH_FLAG_BLOCK.to_vec()
        } else {
            Vec::new()
        };
        let character = |id, pattern| {
            if v200 {
                Character::fresh_v200(id, encoding, pattern)
            } else {
                Character::fresh(id, layout, encoding, pattern, &flag_block)
            }
        };
        let hero = character(HERO_ID, [1, 0, 0, 0]);
        let followers = (0..FRESH_FOLLOWERS)
            .map(|n| character(FOLLOWER_FIRST_ID.saturating_sub(n), [1, 0, 0, 1]))
            .collect();
        let hero_block = HeroBlock {
            hero,
            followers,
            raw_251_bc: fresh_raw("+0x251 +0xbc", vec![0; 2]),
            raw_128: fresh_raw(
                "+0x128 vector",
                FRESH_VECTOR_128
                    .to_le_bytes()
                    .into_iter()
                    .chain((0..FRESH_VECTOR_128).flat_map(|_| [0u8; 4]))
                    .collect(),
            ),
            // The `0x7D` party has no pair lists.
            raw_188_194: fresh_raw(
                "+0x188 +0x194 pairs",
                if v200 { Vec::new() } else { vec![0; 4] },
            ),
        };
        Ok(Self {
            layout,
            header_maps: HeaderMaps::default(),
            map,
            system,
            variables: VariableBlock {
                token: FRESH_TOKEN,
                map_selves: Vec::new(),
                banks: banks.into_iter().map(|n| vec![0; n]).collect(),
                strings: Vec::new(),
                common_ints: Vec::new(),
                common_strings: Vec::new(),
                keyed: Vec::new(),
            },
            hero_block,
            pictures: Vec::new(),
            list: Vec::new(),
            cdb: Vec::new(),
            trailer: vec![CONTAINER_TRAILER],
        })
    }

    /// Reads `state` as a stream of `layout`: the whole of it, to the closing
    /// zero byte.
    pub fn parse(state: &[u8], layout: StateLayout) -> Result<Self, StateError> {
        let mut reader = StateReader::new(state, layout);
        let head = reader.head()?;
        reader.finish(head)
    }

    /// The stream as bytes: the bytes [`Self::parse`] read, when nothing was
    /// changed.
    pub fn write(&self) -> Vec<u8> {
        let mut w = StreamWriter::new(false);
        self.write_to(&mut w);
        w.out
    }

    /// The stream of the `0x7D` layout: seven records in a row,
    /// without the header maps and the record list of the later layouts.
    ///
    /// 1. the map, its events inside it;
    /// 2. the system block;
    /// 3. the variable store, which ends with the common strings;
    /// 4. the party: the hero, the followers, two bytes and the
    ///    vector of 100 words;
    /// 5. the pictures;
    /// 6. the changeable database, behind the marker `0x6f`;
    /// 7. the audio loop channel: one zero byte.
    ///
    /// The closing `0x19` of the container is the trailer.
    fn write_0x7d(&self, w: &mut StreamWriter) {
        self.map.write_0x7d(w);
        self.system.write(w);
        self.variables.write(w, self.layout);
        self.hero_block.hero.write_0x7d(w);
        w.count(self.hero_block.followers.len());
        for follower in &self.hero_block.followers {
            follower.write_0x7d(w);
        }
        w.raw(&self.hero_block.raw_251_bc);
        w.raw(&self.hero_block.raw_128);
        w.i16(i16::try_from(self.pictures.len()).unwrap_or(i16::MAX));
        for picture in &self.pictures {
            picture.write(w, self.layout);
        }
        w.u8(TAIL_MARKER);
        w.count(self.cdb.len());
        for ty in &self.cdb {
            ty.write(w);
        }
        w.u8(0);
        w.bytes(&self.trailer);
    }

    fn write_to(&self, w: &mut StreamWriter) {
        if self.layout == StateLayout::Version200 {
            return self.write_0x7d(w);
        }
        self.header_maps.write(w);
        self.map.write(w);
        self.system.write(w);
        self.variables.write(w, self.layout);
        self.hero_block.hero.write(w);
        w.count(self.hero_block.followers.len());
        for follower in &self.hero_block.followers {
            follower.write(w);
        }
        w.raw(&self.hero_block.raw_251_bc);
        w.raw(&self.hero_block.raw_128);
        w.raw(&self.hero_block.raw_188_194);
        w.i16(i16::try_from(self.pictures.len()).unwrap_or(i16::MAX));
        for picture in &self.pictures {
            picture.write(w, self.layout);
        }
        w.count(self.list.len());
        for entry in &self.list {
            w.text32(&entry.name);
            w.words(&entry.words);
        }
        w.u8(TAIL_MARKER);
        w.count(self.cdb.len());
        for ty in &self.cdb {
            ty.write(w);
        }
        w.u8(0);
        w.bytes(&self.trailer);
    }
}

impl NativeStream {
    /// The names of the fields in which `other` differs from this stream,
    /// for a report: a section's field, or a character's run named by its
    /// object offsets. Never the bytes themselves, which may be game text.
    pub fn differences(&self, other: &Self) -> Vec<String> {
        let (a, b) = (self, other);
        let mut out = Vec::new();
        let mut field = |name: &str, same: bool| {
            if !same {
                out.push(name.to_owned());
            }
        };
        field("layout", a.layout == b.layout);
        field("header maps", a.header_maps == b.header_maps);
        field("map id", a.map.id == b.map.id);
        field("camera", a.map.camera == b.map.camera);
        field("map size", a.map.size == b.map.size);
        field(
            "tiles",
            a.map.tiles == b.map.tiles && a.map.tiles_from_map_file == b.map.tiles_from_map_file,
        );
        field("tileset chip", a.map.tileset_chip == b.map.tileset_chip);
        field(
            "auto-tile chips",
            a.map.autotile_chips == b.map.autotile_chips,
        );
        field("tag table", a.map.tag_table == b.map.tag_table);
        field("map record +0x1eb0", a.map.raw_1eb0 == b.map.raw_1eb0);
        field("map record +0x1e98", a.map.raw_1e98 == b.map.raw_1e98);
        let (x, y) = (&a.variables, &b.variables);
        field("variables: token", x.token == y.token);
        field(
            "variables: self variables of maps",
            x.map_selves == y.map_selves,
        );
        field("variables: banks", x.banks == y.banks);
        field("variables: strings", x.strings == y.strings);
        field(
            "variables: common event numbers",
            x.common_ints == y.common_ints,
        );
        field(
            "variables: common event strings",
            x.common_strings == y.common_strings,
        );
        field("variables: keyed table", x.keyed == y.keyed);
        field("pictures", a.pictures == b.pictures);
        field("list", a.list == b.list);
        field("trailer", a.trailer == b.trailer);
        field("cdb", a.cdb == b.cdb);
        field(
            "followers",
            a.hero_block.followers == b.hero_block.followers,
        );
        field(
            "hero block rest",
            a.hero_block.raw_251_bc == b.hero_block.raw_251_bc
                && a.hero_block.raw_128 == b.hero_block.raw_128
                && a.hero_block.raw_188_194 == b.hero_block.raw_188_194,
        );
        if a.map.events.len() == b.map.events.len() {
            for (x, y) in a.map.events.iter().zip(&b.map.events) {
                let what = format!("event {}", x.character.id);
                piece_differences(
                    &what,
                    &x.character.pieces(),
                    &y.character.pieces(),
                    &mut out,
                );
                if x.tail != y.tail {
                    out.push(format!("{what}: tail"));
                }
            }
        } else {
            out.push("event count".into());
        }
        piece_differences(
            "hero",
            &a.hero_block.hero.pieces(),
            &b.hero_block.hero.pieces(),
            &mut out,
        );
        for (x, y) in a.hero_block.followers.iter().zip(&b.hero_block.followers) {
            let what = format!("follower {}", x.id);
            piece_differences(&what, &x.pieces(), &y.pieces(), &mut out);
        }
        piece_differences("system", &a.system.pieces(), &b.system.pieces(), &mut out);
        out
    }
}

/// The names of the runs in which two lists of pieces differ.
fn piece_differences(what: &str, a: &[Piece], b: &[Piece], out: &mut Vec<String>) {
    if a.len() != b.len() {
        out.push(format!("{what}: {} runs against {}", a.len(), b.len()));
        return;
    }
    for (x, y) in a.iter().zip(b) {
        if x.bytes != y.bytes {
            out.push(format!("{what}: {}", x.name));
        }
    }
}

impl HeaderMaps {
    fn write(&self, w: &mut StreamWriter) {
        for map in [&self.by_key, &self.by_name] {
            w.count(map.len());
            for entry in map {
                match &entry.key {
                    HeaderKey::Key(key) => w.u32(*key),
                    HeaderKey::Name(name) => w.text32(name),
                }
                w.u16(u16::try_from(entry.groups.len()).unwrap_or(u16::MAX));
                for group in &entry.groups {
                    w.u16(u16::try_from(group.len()).unwrap_or(u16::MAX));
                    w.words(group);
                }
            }
        }
    }
}

impl MapRecord {
    /// The map zoom the 11 words hold; `None` when the run is not 11 words (a
    /// hand-built stream) or holds a zoom of no size (below 1 %, which command 290 never stores).
    pub fn map_zoom(&self) -> Option<MapZoom> {
        let mut words = [0_i32; 11];
        let (chunks, remainder) = self.raw_1eb0.bytes.as_chunks::<4>();
        if chunks.len() != words.len() || !remainder.is_empty() {
            return None;
        }
        for (word, chunk) in words.iter_mut().zip(chunks) {
            *word = i32::from_le_bytes(*chunk);
        }
        let zoom = MapZoom::from_raw_words(words);
        (words[5] >= 1 && words[10] >= 1).then_some(zoom)
    }

    /// Puts `zoom` in the 11 words.
    pub fn set_map_zoom(&mut self, zoom: &MapZoom) {
        self.raw_1eb0.bytes = zoom
            .to_raw_words()
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
    }

    /// The map record of a `0x7D` stream: the width and the
    /// height, three layers of tiles with no `-1` marker, 15 auto-tile chip
    /// names, and the events as `0x7D` characters with no tail.
    fn write_0x7d(&self, w: &mut StreamWriter) {
        w.i32(self.id);
        w.i32(self.camera.0);
        w.i32(self.camera.1);
        w.u32(self.size.0);
        w.u32(self.size.1);
        if self.tiles.is_empty() {
            // The `0x7D` record has no `-1` marker to omit the grid with: a
            // map whose grid is read from its file keeps its length as zeros,
            // which `v200_map` reads back as omitted.
            let count = usize::try_from(self.size.0)
                .unwrap_or(0)
                .saturating_mul(usize::try_from(self.size.1).unwrap_or(0))
                .saturating_mul(usize::try_from(V200_LAYERS).unwrap_or(0));
            for _ in 0..count {
                w.i32(0);
            }
        } else {
            w.words(&self.tiles);
        }
        w.text32(&self.tileset_chip);
        for chip in &self.autotile_chips {
            w.text32(chip);
        }
        w.vec32(&self.tag_table);
        w.count(self.events.len());
        for event in &self.events {
            event.character.write_0x7d(w);
        }
        w.raw(&self.raw_1eb0);
        w.raw(&self.raw_1e98);
    }

    fn write(&self, w: &mut StreamWriter) {
        w.i32(self.id);
        w.i32(self.camera.0);
        w.i32(self.camera.1);
        w.u32(self.size.0);
        w.u32(self.size.1);
        w.u32(self.size.2);
        if self.tiles_from_map_file {
            w.i32(-1);
        } else {
            w.words(&self.tiles);
        }
        w.text32(&self.tileset_chip);
        for chip in &self.autotile_chips {
            w.text32(chip);
        }
        w.vec32(&self.tag_table);
        w.count(self.events.len());
        for event in &self.events {
            event.character.write(w);
            if let Some(tail) = &event.tail {
                w.u8(tail.flag);
                if tail.flag != 0 {
                    w.text16(&tail.name);
                }
            }
        }
        w.raw(&self.raw_1eb0);
        w.raw(&self.raw_1e98);
    }
}

impl VariableBlock {
    /// The store; the `0x7D` layout ends it with the common strings, where
    /// the later ones add the keyed table.
    fn write(&self, w: &mut StreamWriter, layout: StateLayout) {
        w.i32(self.token);
        w.count(self.map_selves.len());
        for events in &self.map_selves {
            w.count(events.len());
            for values in events {
                w.u8(u8::try_from(values.len()).unwrap_or(u8::MAX));
                w.words(values);
            }
        }
        w.count(self.banks.len());
        for bank in &self.banks {
            w.vec32(bank);
        }
        w.count(self.strings.len());
        for string in &self.strings {
            w.text32(string);
        }
        w.count(self.common_ints.len());
        for values in &self.common_ints {
            w.u8(u8::try_from(values.len()).unwrap_or(u8::MAX));
            w.words(values);
        }
        w.count(self.common_strings.len());
        for strings in &self.common_strings {
            w.u8(u8::try_from(strings.len()).unwrap_or(u8::MAX));
            for string in strings {
                w.text32(string);
            }
        }
        if layout == StateLayout::Version200 {
            return;
        }
        w.count(self.keyed.len());
        for &(key, value) in &self.keyed {
            w.i32(key);
            w.u8(value);
        }
    }
}

/// The word of `raw_effects_50`. Game.exe fills it with the
/// 0-based bytecode command line of the event that showed the picture, the
/// last word of its debug caller tuple (map, map event, common event, line); the draw order ignores it, which
/// sorts by `(z_order, id)` only.
///
/// The engine does not record the caller, so it keeps the picture's rank
/// among the pictures shown here, which is all a load needs to restore the
/// relative order the pictures were shown in.
const SHOW_ORDER_WORD: usize = 17;

impl Picture {
    /// The anchor code (in the `0x7D` layout): the `i16`
    /// at bytes `2..4` of [`Self::raw_310_311_300`]; `0` if the run is short.
    pub fn anchor_code(&self) -> i16 {
        match self.raw_310_311_300.bytes.get(2..4) {
            Some(&[lo, hi]) => i16::from_le_bytes([lo, hi]),
            _ => 0,
        }
    }

    /// Sets the anchor code, leaving the other bytes of the run as stored.
    pub fn set_anchor_code(&mut self, code: i16) {
        if let Some(slot) = self.raw_310_311_300.bytes.get_mut(2..4) {
            slot.copy_from_slice(&code.to_le_bytes());
        }
    }

    /// Whether the picture is drawn in map coordinates ("link to scroll"): the first byte of
    /// [`Self::raw_2fe_2ff`] (in the `0x7D` layout). `false` if the run is
    /// short.
    pub fn link_to_scroll(&self) -> bool {
        self.raw_2fe_2ff.bytes.first().copied().unwrap_or(0) != 0
    }

    /// Sets [`Self::link_to_scroll`], leaving the second byte of the run as stored. A run
    /// shorter than two bytes is first padded with zeros.
    pub fn set_link_to_scroll(&mut self, linked: bool) {
        let bytes = &mut self.raw_2fe_2ff.bytes;
        if bytes.len() < 2 {
            bytes.resize(2, 0);
        }
        if let Some(flag) = bytes.first_mut() {
            *flag = u8::from(linked);
        }
    }

    /// A picture of the `0x7D` layout: what is decoded of it, and the rest of
    /// the record as it was stored.
    fn v200(
        id: i32,
        raw_310_311_300: Raw,
        [is_text, is_window]: [u8; 2],
        text: RawText,
        raw_7d_rest: Raw,
    ) -> Self {
        let none = |name| Raw {
            name,
            bytes: Vec::new(),
            text: false,
        };
        let word = |at: usize| {
            raw_7d_rest
                .bytes
                .get(at..at.saturating_add(4))
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map_or(0, i32::from_le_bytes)
        };
        let (x, y) = (word(0), word(4));
        let (zoom_w, zoom_h) = (word(36), word(40));
        let mut corners = [0; 16];
        for (i, corner) in corners.iter_mut().take(8).enumerate() {
            *corner = word(V200_CORNERS_AT.saturating_add(i.saturating_mul(4)));
        }
        let (head, tail) = corners.split_at_mut(8);
        tail.copy_from_slice(head);
        let raw_2fe_2ff = Raw {
            name: "+0x2fe +0x2ff",
            bytes: raw_7d_rest
                .bytes
                .get(V200_FLAGS_AT..V200_FLAGS_AT.saturating_add(2))
                .map(<[u8]>::to_vec)
                .unwrap_or_default(),
            text: false,
        };
        let transform = raw_7d_rest
            .bytes
            .get(V200_FLAGS_AT.saturating_add(2))
            .copied()
            .unwrap_or(0);
        Self {
            id,
            raw_310_311_300,
            is_text,
            is_window,
            text,
            position: [x, y, x, y],
            window_size: (word(8), word(12)),
            pattern: word(16),
            opacity: word(20),
            opacity_start: word(20),
            word_1f8: word(24),
            frames_remaining: word(28),
            duration: word(32),
            zoom: [zoom_w, zoom_h, zoom_w, zoom_h],
            angle: word(44),
            angle_start: word(44),
            raw_240_effects: none("+0x240 … +0x254, colors, command 290 state"),
            raw_2fe_2ff,
            transform,
            corners,
            raw_effects_50: none("+0x3f8 … +0x4d4 effect and shape words"),
            raw_4e0: none("+0x4e0 vector of vectors"),
            raw_52c_548: none("+0x52c +0x530 +0x538 +0x53c +0x540 +0x544 +0x548"),
            z_order: 0,
            raw_564: none("+0x564"),
            raw_flag_37c: none("trailing flag +0x37c …"),
            raw_7d_rest,
        }
    }

    /// The word, which this engine stores as the rank the picture
    /// was shown at among the pictures of the save (0 for the first shown);
    /// Game.exe's own value is a caller line number, debug metadata only (see
    /// `SHOW_ORDER_WORD`). `None` when the effect run is short.
    pub fn show_order(&self) -> Option<i32> {
        let at = SHOW_ORDER_WORD * 4;
        let word = self.raw_effects_50.bytes.get(at..at + 4)?;
        Some(i32::from_le_bytes(word.try_into().ok()?))
    }

    /// Sets [`Self::show_order`]; nothing changes when the effect run is
    /// short.
    pub fn set_show_order(&mut self, order: i32) {
        let at = SHOW_ORDER_WORD * 4;
        if let Some(word) = self.raw_effects_50.bytes.get_mut(at..at + 4) {
            word.copy_from_slice(&order.to_le_bytes());
        }
    }

    /// The six color words `[r, g, b]` start then target: `raw_240_effects[0..24]`, or
    /// `raw_7d_rest[48..72]` in the `0x7D` layout (which keeps no `raw_240_effects`).
    fn color_words(&self) -> Option<&[u8]> {
        if self.raw_240_effects.bytes.is_empty() {
            self.raw_7d_rest
                .bytes
                .get(V200_COLOR_AT..V200_COLOR_AT.saturating_add(COLOR_BYTES))
        } else {
            self.raw_240_effects.bytes.get(..COLOR_BYTES)
        }
    }

    /// Mutable [`Self::color_words`].
    fn color_words_mut(&mut self) -> Option<&mut [u8]> {
        if self.raw_240_effects.bytes.is_empty() {
            self.raw_7d_rest
                .bytes
                .get_mut(V200_COLOR_AT..V200_COLOR_AT.saturating_add(COLOR_BYTES))
        } else {
            self.raw_240_effects.bytes.get_mut(..COLOR_BYTES)
        }
    }

    /// The picture's tint as Red, Green and Blue percentages (`0..=200`, untinted is 100),
    /// read from the target half of the stored color pair: `trunc(stored / 2.55 + 0.5 + 100)`.
    /// An absent or short run reads as untinted.
    pub fn rgb_color(&self) -> [i32; 3] {
        let mut color = [UNTINTED_PERCENT; 3];
        if let Some(words) = self.color_words() {
            let (chunks, _) = words.as_chunks::<4>();
            for (percent, word) in color.iter_mut().zip(chunks.iter().skip(3)) {
                *percent = stored_to_percent(i32::from_le_bytes(*word));
            }
        }
        color
    }

    /// Sets [`Self::rgb_color`]: both the start and the target half of the stored pair are
    /// written, as an idle picture holds them. Nothing changes when the run is absent.
    pub fn set_rgb_color(&mut self, color: [i32; 3]) {
        if let Some(words) = self.color_words_mut() {
            let stored = color.map(percent_to_stored);
            let (chunks, _) = words.as_chunks_mut::<4>();
            for (slot, value) in chunks.iter_mut().zip(stored.into_iter().cycle()) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
        }
    }

    /// The `0x7D` record's bytes after the text: the stored run with the decoded fields
    /// written over it, the rest as it was stored.
    fn v200_rest(&self) -> Raw {
        let mut rest = self.raw_7d_rest.clone();
        let mut put = |at: usize, value: i32| {
            if let Some(slot) = rest.bytes.get_mut(at..at.saturating_add(4)) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
        };
        put(0, self.position[0]);
        put(4, self.position[1]);
        put(8, self.window_size.0);
        put(12, self.window_size.1);
        put(16, self.pattern);
        put(20, self.opacity);
        put(24, self.word_1f8);
        put(28, self.frames_remaining);
        put(32, self.duration);
        put(36, self.zoom[0]);
        put(40, self.zoom[1]);
        put(44, self.angle);
        for (i, &corner) in self.corners.iter().take(8).enumerate() {
            put(V200_CORNERS_AT.saturating_add(i.saturating_mul(4)), corner);
        }
        if let Some(slot) = rest
            .bytes
            .get_mut(V200_FLAGS_AT..V200_FLAGS_AT.saturating_add(2))
            && self.raw_2fe_2ff.bytes.len() == 2
        {
            slot.copy_from_slice(&self.raw_2fe_2ff.bytes);
        }
        if let Some(slot) = rest.bytes.get_mut(V200_FLAGS_AT.saturating_add(2)) {
            *slot = self.transform;
        }
        rest
    }

    /// The picture as the stream stores it in `layout`.
    pub fn record(&self, layout: StateLayout) -> Vec<u8> {
        let mut w = StreamWriter::new(false);
        self.write(&mut w, layout);
        w.out
    }

    /// The picture a stream record of `layout` holds; the record must be
    /// the whole of `bytes`.
    pub fn from_record(bytes: &[u8], layout: StateLayout) -> Result<Self, StateError> {
        let mut reader = StateReader::new(bytes, layout);
        let picture = reader.picture()?;
        if reader.rest.is_empty() {
            Ok(picture)
        } else {
            Err(StateError::Malformed)
        }
    }

    fn write(&self, w: &mut StreamWriter, layout: StateLayout) {
        w.i32(self.id);
        w.raw(&self.raw_310_311_300);
        w.u8(self.is_text);
        w.u8(self.is_window);
        if layout == StateLayout::Version200 {
            w.text16(&self.text);
            w.raw(&self.v200_rest());
            return;
        }
        if layout == StateLayout::Version300 {
            w.text32(&self.text);
        } else {
            w.text16(&self.text);
        }
        w.words(&self.position);
        w.i32(self.window_size.0);
        w.i32(self.window_size.1);
        w.i32(self.pattern);
        w.i32(self.opacity);
        w.i32(self.opacity_start);
        w.i32(self.word_1f8);
        w.i32(self.frames_remaining);
        w.i32(self.duration);
        w.words(&self.zoom);
        w.i32(self.angle);
        w.i32(self.angle_start);
        w.raw(&self.raw_240_effects);
        w.raw(&self.raw_2fe_2ff);
        w.u8(self.transform);
        w.words(&self.corners);
        w.raw(&self.raw_effects_50);
        w.raw(&self.raw_4e0);
        w.raw(&self.raw_52c_548);
        w.i32(self.z_order);
        w.raw(&self.raw_564);
        w.raw(&self.raw_flag_37c);
    }
}

impl CdbType {
    fn write(&self, w: &mut StreamWriter) {
        w.bytes(&DATABASE_TYPE_SEPARATOR);
        w.u32(self.unknown1);
        w.count(self.index_infos.len());
        if let Some(unknown2) = &self.unknown2 {
            w.text32(unknown2);
        }
        for &info in &self.index_infos {
            w.u32(info);
        }
        w.count(self.rows.len());
        for row in &self.rows {
            w.words(&row.ints);
            for string in &row.strings {
                w.text32(string);
            }
        }
    }
}

/// Game.exe's factor from a channel percent step to the `-255..=255` stored scale.
const COLOR_SCALE: f64 = 2.55;
/// A channel percent without tint.
const UNTINTED_PERCENT: i32 = 100;
/// The six color words (start then target, `[r, g, b]` each) in bytes.
const COLOR_BYTES: usize = 24;
/// Where the color words start in the `0x7D` record after the text.
const V200_COLOR_AT: usize = 48;

/// The percent `stored` stands for: `trunc(stored / 2.55 + 0.5 + 100)`.
fn stored_to_percent(stored: i32) -> i32 {
    let percent = f64::from(stored) / COLOR_SCALE + 100.5;
    // `as` from a float truncates and saturates, which is the intent.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0, which is the `cvttsd2si` truncation"
    )]
    let truncated = percent.trunc() as i32;
    truncated
}

/// The stored word of an idle picture's `percent`: `round((percent - 100) × 2.55)`.
fn percent_to_stored(percent: i32) -> i32 {
    let steps = f64::from(percent.saturating_sub(UNTINTED_PERCENT));
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0; the value is rounded already"
    )]
    let stored = (steps * COLOR_SCALE).round() as i32;
    stored
}

/// The runs `write` emits, named.
fn pieces(write: impl FnOnce(&mut StreamWriter)) -> Vec<Piece> {
    let mut w = StreamWriter::new(true);
    write(&mut w);
    let out = w.out;
    w.pieces
        .unwrap_or_default()
        .into_iter()
        .map(|(name, text, range)| Piece {
            name,
            text,
            bytes: out.get(range).map(<[u8]>::to_vec).unwrap_or_default(),
        })
        .collect()
}

/// The stream's bytes, appended field by field; with `recording` it also
/// notes where each named run lies.
struct StreamWriter {
    out: Vec<u8>,
    pieces: Option<Vec<(&'static str, bool, std::ops::Range<usize>)>>,
}

impl StreamWriter {
    fn new(recording: bool) -> Self {
        Self {
            out: Vec::new(),
            pieces: recording.then(Vec::new),
        }
    }

    /// Runs `write` and notes what it appended under `name`.
    fn mark(&mut self, name: &'static str, text: bool, write: impl FnOnce(&mut Self)) {
        let start = self.out.len();
        write(self);
        let end = self.out.len();
        if let Some(pieces) = &mut self.pieces
            && end > start
        {
            pieces.push((name, text, start..end));
        }
    }

    fn raw(&mut self, raw: &Raw) {
        self.mark(raw.name, raw.text, |w| w.bytes(&raw.bytes));
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    fn u8(&mut self, value: u8) {
        self.out.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.bytes(&value.to_le_bytes());
    }

    fn i16(&mut self, value: i16) {
        self.bytes(&value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.bytes(&value.to_le_bytes());
    }

    /// A count of records, as the `i32` the stream stores.
    fn count(&mut self, count: usize) {
        self.u32(u32::try_from(count).unwrap_or(u32::MAX));
    }

    fn words(&mut self, words: &[i32]) {
        for &word in words {
            self.i32(word);
        }
    }

    /// `i32 n` then `n` words.
    fn vec32(&mut self, words: &[i32]) {
        self.count(words.len());
        self.words(words);
    }

    /// `u16 n` then `n` bytes.
    fn text16(&mut self, text: &RawText) {
        self.u16(u16::try_from(text.0.len()).unwrap_or(u16::MAX));
        self.bytes(&text.0);
    }

    /// `i32 n` then `n` bytes.
    fn text32(&mut self, text: &RawText) {
        self.count(text.0.len());
        self.bytes(&text.0);
    }
}

/// The sections up to the end of the followers: what the map, the party and
/// the hero show, and the reader's way into the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamHead {
    pub(crate) header_maps: HeaderMaps,
    pub(crate) map: MapRecord,
    pub(crate) system: SystemBlock,
    pub(crate) variables: VariableBlock,
    pub(crate) hero: Character,
    pub(crate) followers: Vec<Character>,
}

/// A cursor over a state stream: every read is bounds-checked, and a skip
/// past the end is an error, never a panic or an allocation.
pub(crate) struct StateReader<'a> {
    rest: &'a [u8],
    layout: StateLayout,
}

impl<'a> StateReader<'a> {
    pub(crate) fn new(state: &'a [u8], layout: StateLayout) -> Self {
        Self {
            rest: state,
            layout,
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], StateError> {
        let (head, rest) = self.rest.split_at_checked(n).ok_or(StateError::Truncated)?;
        self.rest = rest;
        Ok(head)
    }

    /// Passes over `n` bytes the walk does not interpret.
    fn skip(&mut self, n: usize) -> Result<(), StateError> {
        self.take(n).map(drop)
    }

    /// Passes over `n` words of 4 bytes.
    fn skip_words(&mut self, n: usize) -> Result<(), StateError> {
        self.skip(n.checked_mul(4).ok_or(StateError::Truncated)?)
    }

    /// The next `N` bytes.
    fn array<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        self.take(N)?.try_into().map_err(|_| StateError::Truncated)
    }

    fn u8(&mut self) -> Result<u8, StateError> {
        let [byte] = self.array()?;
        Ok(byte)
    }

    fn u16(&mut self) -> Result<u16, StateError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn i16(&mut self) -> Result<i16, StateError> {
        Ok(i16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, StateError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn i32(&mut self) -> Result<i32, StateError> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    /// The next `i32`, without reading it.
    fn peek_i32(&self) -> Result<i32, StateError> {
        let word = self.rest.first_chunk::<4>().ok_or(StateError::Truncated)?;
        Ok(i32::from_le_bytes(*word))
    }

    /// A count of records. Counts are written as `i32` or `u32`; a negative
    /// one is read as the huge number it is as `u32`, which the stream's
    /// length rules out when the records are read.
    fn count(&mut self) -> Result<usize, StateError> {
        usize::try_from(self.u32()?).map_err(|_| StateError::Malformed)
    }

    /// A non-negative `i32` field.
    fn non_negative(&mut self) -> Result<u32, StateError> {
        u32::try_from(self.i32()?).map_err(|_| StateError::Malformed)
    }

    /// `n` words.
    fn words_vec(&mut self, n: usize) -> Result<Vec<i32>, StateError> {
        let bytes = self.take(n.checked_mul(4).ok_or(StateError::Truncated)?)?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| i32::from_le_bytes(*word))
            .collect())
    }

    /// `N` words.
    fn words<const N: usize>(&mut self) -> Result<[i32; N], StateError> {
        let mut words = [0; N];
        for word in &mut words {
            *word = self.i32()?;
        }
        Ok(words)
    }

    /// `i32 n` then `n` words.
    fn vec32(&mut self) -> Result<Vec<i32>, StateError> {
        let n = self.count()?;
        self.words_vec(n)
    }

    /// `u16 n` then `n` bytes (the terminator is among them).
    fn text16(&mut self) -> Result<RawText, StateError> {
        let len = usize::from(self.u16()?);
        Ok(RawText(self.take(len)?.to_vec()))
    }

    /// `i32 n` then `n` bytes (the terminator is among them).
    fn text32(&mut self) -> Result<RawText, StateError> {
        let len = self.count()?;
        Ok(RawText(self.take(len)?.to_vec()))
    }

    /// `u16 n` then `n` bytes, passed over.
    fn skip_text16(&mut self) -> Result<(), StateError> {
        let len = usize::from(self.u16()?);
        self.skip(len)
    }

    /// `i32 n` then `n` bytes, passed over.
    fn skip_text32(&mut self) -> Result<(), StateError> {
        let len = self.count()?;
        self.skip(len)
    }

    /// `i32 n` then `n` words, passed over.
    fn skip_vec32(&mut self) -> Result<(), StateError> {
        let n = self.count()?;
        self.skip_words(n)
    }

    /// `i32 n` then `n` of `each` bytes, passed over.
    fn skip_records(&mut self, each: usize) -> Result<(), StateError> {
        let n = self.count()?;
        self.skip(n.checked_mul(each).ok_or(StateError::Truncated)?)
    }

    /// `n` bytes of the stream as the run `name`.
    fn raw(&mut self, name: &'static str, n: usize) -> Result<Raw, StateError> {
        Ok(Raw {
            name,
            bytes: self.take(n)?.to_vec(),
            text: false,
        })
    }

    /// What `walk` passes over, as the run `name`: the way a run of a
    /// structure the spec does not name is found and kept.
    fn capture(
        &mut self,
        name: &'static str,
        text: bool,
        walk: impl FnOnce(&mut Self) -> Result<(), StateError>,
    ) -> Result<Raw, StateError> {
        let before = self.rest;
        walk(self)?;
        // `rest` is what is left of `before` once the walk has taken its bytes.
        let used = before.len().saturating_sub(self.rest.len());
        Ok(Raw {
            name,
            bytes: before.get(..used).ok_or(StateError::Malformed)?.to_vec(),
            text,
        })
    }

    /// The sections up to the end of the followers.
    pub(crate) fn head(&mut self) -> Result<StreamHead, StateError> {
        if self.layout == StateLayout::Version200 {
            return self.v200_head();
        }
        let header_maps = self.header_maps()?;
        let map = self.map_record()?;
        let system = self.system_block()?;
        let variables = self.variable_block()?;
        let (hero, followers) = self.party(Self::character, |c| c.id)?;
        Ok(StreamHead {
            header_maps,
            map,
            system,
            variables,
            hero,
            followers,
        })
    }

    /// The hero (id `-2`), then the follower count and the followers (ids
    /// `-3`, `-4`, …), each read by `read`; an id out of that order means the
    /// walk went astray.
    fn party<C>(
        &mut self,
        read: impl Fn(&mut Self) -> Result<C, StateError>,
        id: impl Fn(&C) -> i32,
    ) -> Result<(C, Vec<C>), StateError> {
        let hero = read(self)?;
        if id(&hero) != HERO_ID {
            return Err(StateError::Malformed);
        }
        let mut followers = Vec::new();
        for n in 0..self.count()? {
            let follower = read(self)?;
            if i32::try_from(n)
                .ok()
                .and_then(|n| FOLLOWER_FIRST_ID.checked_sub(n))
                != Some(id(&follower))
            {
                return Err(StateError::Malformed);
            }
            followers.push(follower);
        }
        Ok((hero, followers))
    }

    /// The records of a `0x7D` stream up to the end of the followers, in the
    /// order of the v2 game's reader: the map record,
    /// the system record, the variable store, then
    /// the party (the hero, the follower count, the followers).
    /// There are no header maps. The record readers test the version magic
    /// before each field later builds added; at `0x7D` every such field is
    /// present.
    fn v200_head(&mut self) -> Result<StreamHead, StateError> {
        let map = self.v200_map()?;
        let system = self.v200_system()?;
        let variables = self.variable_block()?;
        let (hero, followers) = self.party(Self::v200_character, |c| c.id)?;
        Ok(StreamHead {
            header_maps: HeaderMaps::default(),
            map,
            system,
            variables,
            hero,
            followers,
        })
    }

    /// How many bytes of the stream follow the system block: the variable
    /// block's token and everything after it. The walk stops there.
    pub(crate) fn remaining_at_variable_block(&mut self) -> Result<usize, StateError> {
        if self.layout == StateLayout::Version200 {
            self.v200_map()?;
            self.v200_system()?;
        } else {
            self.header_maps()?;
            self.map_record()?;
            self.system_block()?;
        }
        Ok(self.rest.len())
    }

    /// The rest of the hero block, the pictures, the record list, the
    /// marker, the changeable database and the closing zero.
    pub(crate) fn finish(&mut self, head: StreamHead) -> Result<NativeStream, StateError> {
        let raw_251_bc = self.raw("+0x251 +0xbc", 2)?;
        let raw_128 = self.capture("+0x128 vector", false, Self::skip_vec32)?;
        // The `0x7D` party has no pair lists, and its stream no record list.
        let v200 = self.layout == StateLayout::Version200;
        let raw_188_194 = if v200 {
            self.raw("+0x188 +0x194 pairs", 0)?
        } else {
            self.capture("+0x188 +0x194 pairs", false, |r| r.skip_records(8))?
        };
        let picture_count = usize::try_from(self.i16()?).map_err(|_| StateError::Malformed)?;
        let mut pictures = Vec::new();
        for _ in 0..picture_count {
            pictures.push(self.picture()?);
        }
        let mut list = Vec::new();
        for _ in 0..if v200 { 0 } else { self.count()? } {
            list.push(ListEntry {
                name: self.text32()?,
                words: self.words()?,
            });
        }
        if self.u8()? != TAIL_MARKER {
            return Err(StateError::Malformed);
        }
        let mut cdb = Vec::new();
        for _ in 0..self.count()? {
            cdb.push(self.cdb_type()?);
        }
        if self.u8()? != 0 {
            return Err(StateError::Malformed);
        }
        Ok(NativeStream {
            layout: self.layout,
            header_maps: head.header_maps,
            map: head.map,
            system: head.system,
            variables: head.variables,
            hero_block: HeroBlock {
                hero: head.hero,
                followers: head.followers,
                raw_251_bc,
                raw_128,
                raw_188_194,
            },
            pictures,
            list,
            cdb,
            trailer: self.rest.to_vec(),
        })
    }

    /// The two keyed maps of vectors that open the stream.
    fn header_maps(&mut self) -> Result<HeaderMaps, StateError> {
        let mut maps = HeaderMaps::default();
        for named in [false, true] {
            let mut entries = Vec::new();
            for _ in 0..self.count()? {
                let key = if named {
                    HeaderKey::Name(self.text32()?)
                } else {
                    HeaderKey::Key(self.u32()?)
                };
                let mut groups = Vec::new();
                for _ in 0..self.u16()? {
                    let inner = usize::from(self.u16()?);
                    groups.push(self.words_vec(inner)?);
                }
                entries.push(HeaderEntry { key, groups });
            }
            if named {
                maps.by_name = entries;
            } else {
                maps.by_key = entries;
            }
        }
        Ok(maps)
    }

    /// The map record.
    fn map_record(&mut self) -> Result<MapRecord, StateError> {
        let id = self.i32()?;
        let camera = (self.i32()?, self.i32()?);
        let size = (
            self.non_negative()?,
            self.non_negative()?,
            self.non_negative()?,
        );
        let tile_count = [size.0, size.1, size.2]
            .into_iter()
            .try_fold(1usize, |area, side| {
                area.checked_mul(usize::try_from(side).ok()?)
            })
            .ok_or(StateError::Truncated)?;
        // The reader peeks one word: a `-1` is a marker followed by no tiles, any
        // other word is the first tile.
        let tiles_from_map_file = self.peek_i32()? == -1;
        let tiles = if tiles_from_map_file {
            self.i32()?;
            Vec::new()
        } else {
            self.words_vec(tile_count)?
        };
        // The base chip name and the 31 auto-tile chip names, then the tile
        // tag table.
        let tileset_chip = self.text32()?;
        let mut autotile_chips = Vec::new();
        for _ in 0..31 {
            autotile_chips.push(self.text32()?);
        }
        let tag_table = self.vec32()?;
        let mut events = Vec::new();
        for _ in 0..self.count()? {
            let character = self.character()?;
            let tail = if self.layout.has_extended_characters() {
                Some(self.event_tail()?)
            } else {
                None
            };
            events.push(MapEvent { character, tail });
        }
        let raw_1eb0 = self.raw("+0x1eb0 … +0x1ed8", 11 * 4)?;
        let raw_1e98 = self.capture("+0x1e98 vector", false, Self::skip_vec32)?;
        Ok(MapRecord {
            id,
            camera,
            size,
            tiles,
            tiles_from_map_file,
            tileset_chip,
            autotile_chips,
            tag_table,
            events,
            raw_1eb0,
            raw_1e98,
        })
    }

    /// What follows a map event in the later builds: a flag, and with it a
    /// string of `u16 n` bytes.
    fn event_tail(&mut self) -> Result<EventTail, StateError> {
        let flag = self.u8()?;
        let name = if flag != 0 {
            self.text16()?
        } else {
            RawText::default()
        };
        Ok(EventTail { flag, name })
    }

    /// A character object: a map event, the hero or a follower.
    fn character(&mut self) -> Result<Character, StateError> {
        let extended = self.layout.has_extended_characters();
        let id = self.i32()?;
        let half_tile = (self.i32()?, self.i32()?);
        let raw_c0_ba = self.raw(names::C0_BA, 4 + 1)?;
        let raw_getters = self.raw(names::GETTERS, if extended { 8 } else { 0 })?;
        let raw_44 = self.raw(names::TILE, 4)?;
        let graphic = self.text16()?;
        let raw_48_4a = self.raw(names::OPACITY, 4)?;
        let direction = self.i16()?;
        let raw_4e_56_57 = self.raw(names::PATTERN, 2 + 2)?;
        let route_7c = self.capture(names::ROUTE_7C, false, Self::move_route)?;
        let route_90 = self.capture(names::ROUTE_90, false, Self::move_route)?;
        let raw_counters = self.raw(names::COUNTERS, 8 + 4 + 3)?;
        let raw_c4 = self.capture(names::VECTOR_C4, false, Self::skip_vec32)?;
        let raw_a8_words = self.raw(names::A8_WORDS, 2 + 32)?;
        // The per-character string table: `i16 n` of (key, string).
        let strings_08 = self.capture(names::STRINGS_08, true, |r| {
            for _ in 0..r.i16()?.max(0) {
                r.skip(4)?;
                r.skip_text16()?;
            }
            Ok(())
        })?;
        let raw_144_50 = self.raw(names::W144_50, 4 + 1 + 4 + 4 + 4 + 4)?;
        // Four integer maps of (key, value).
        let maps_1a4 = self.capture(names::MAPS_1A4, false, |r| {
            if r.i32()? != CHARACTER_INT_MAPS {
                return Err(StateError::Malformed);
            }
            for _ in 0..4 {
                r.skip_records(8)?;
            }
            Ok(())
        })?;
        let raw_78 = self.raw(names::W78, 4)?;
        // The kind: 1 adds six words (the owning event's page and
        // interpreter position).
        let kind = self.i32()?;
        let raw_interpreter = self.raw(names::INTERPRETER, if kind == 1 { 6 * 4 } else { 0 })?;
        let raw_11c = self.raw(names::W11C, 4)?;
        let raw_flag_d8 = if extended {
            self.capture(names::FLAG_D8, false, |r| {
                if r.u8()? != 0 {
                    r.skip_words(8)?;
                }
                Ok(())
            })?
        } else {
            self.raw(names::FLAG_D8, 0)?
        };
        Ok(Character {
            id,
            half_tile,
            raw_c0_ba,
            raw_getters,
            raw_44,
            graphic,
            raw_48_4a,
            direction,
            raw_4e_56_57,
            route_7c,
            route_90,
            raw_counters,
            raw_c4,
            raw_a8_words,
            strings_08,
            raw_144_50,
            maps_1a4,
            raw_78,
            kind,
            raw_interpreter,
            raw_11c,
            raw_flag_d8,
        })
    }

    /// A move route: six flags, then commands of an id, an
    /// argument count, the arguments and a short string.
    fn move_route(&mut self) -> Result<(), StateError> {
        self.skip(6)?;
        for _ in 0..self.count()? {
            self.skip(1)?;
            let args = usize::from(self.u8()?);
            self.skip_words(args)?;
            let len = usize::from(self.u8()?);
            self.skip(len)?;
        }
        Ok(())
    }

    /// The map record of a `0x7D` stream: the id, the camera,
    /// the width and the height, the tiles of three layers, the base chip
    /// name, the auto-tile chip names, the tile tag table and the map
    /// events, then 11 words and the vector.
    /// Unlike the later layouts, the tiles have no `-1` marker.
    fn v200_map(&mut self) -> Result<MapRecord, StateError> {
        let id = self.i32()?;
        let camera = (self.i32()?, self.i32()?);
        let size = (self.non_negative()?, self.non_negative()?, V200_LAYERS);
        let tile_count = [size.0, size.1, size.2]
            .into_iter()
            .try_fold(1usize, |area, side| {
                area.checked_mul(usize::try_from(side).ok()?)
            })
            .ok_or(StateError::Truncated)?;
        let mut tiles = self.words_vec(tile_count)?;
        // An all-zero grid is how the writer keeps an omitted one in a record
        // that has no marker for it.
        let tiles_from_map_file = tile_count > 0 && tiles.iter().all(|&tile| tile == 0);
        if tiles_from_map_file {
            tiles.clear();
        }
        let tileset_chip = self.text32()?;
        let mut autotile_chips = Vec::new();
        for _ in 0..V200_AUTOTILES {
            autotile_chips.push(self.text32()?);
        }
        let tag_table = self.vec32()?;
        let mut events = Vec::new();
        for _ in 0..self.count()? {
            events.push(MapEvent {
                character: self.v200_character()?,
                tail: None,
            });
        }
        let raw_1eb0 = self.raw(V200_WORDS_RUN, 11 * 4)?;
        let raw_1e98 = self.capture(V200_VECTOR_RUN, false, Self::skip_vec32)?;
        Ok(MapRecord {
            id,
            camera,
            size,
            tiles,
            tiles_from_map_file,
            tileset_chip,
            autotile_chips,
            tag_table,
            events,
            raw_1eb0,
            raw_1e98,
        })
    }

    /// The system record of a `0x7D` stream (the object), kept as one run: its fields are not decoded.
    fn v200_system(&mut self) -> Result<SystemBlock, StateError> {
        let raw = self.capture(V200_SYSTEM_RUN, true, Self::v200_system_walk)?;
        Ok(SystemBlock {
            parts: vec![SystemPart::Raw(raw)],
        })
    }

    /// The fields of the system record of a `0x7D` stream: fixed fields, a
    /// vector of strings and one of words, then fields and `u16`-length
    /// strings.
    fn v200_system_walk(&mut self) -> Result<(), StateError> {
        self.v200_system_scan().map(drop)
    }

    /// Walks the record as [`Self::v200_system_walk`] does and returns how many bytes follow
    /// the start of the music's text, the first of the two `u16`-length strings
    /// of.
    fn v200_system_scan(&mut self) -> Result<(usize, usize), StateError> {
        // six words, (18 bytes),.
        self.skip(2 + 4 * 6 + 4 * 9 + 0x12 + 2 + 2 + 6 + 2 + 2 + 4 * 9)?;
        //
        self.skip(1 + 2 + 4 + 4 + 2 * 4 + 4 * 3 + 1 + 4 * 5 + 1)?;
        // strings, `i32` lengths.
        for _ in 0..self.count()? {
            self.skip_text32()?;
        }
        self.skip_vec32()?;
        // then (system variable 37, an `i16`).
        self.skip(4 * 11)?;
        let spacing_rest = self.rest.len();
        self.skip(2)?;
        // then.
        self.skip_text16()?;
        self.skip_text16()?;
        self.skip_words(4)?;
        //
        let music_rest = self.rest.len();
        for _ in 0..2 {
            self.skip_text16()?;
            self.skip_words(3)?;
        }
        //
        self.skip_text16()?;
        self.skip_text16()?;
        self.skip(2)?;
        // then.
        for _ in 0..3 {
            self.skip_text16()?;
        }
        self.skip_words(3)?;
        Ok((music_rest, spacing_rest))
    }

    /// A character of the `0x7D` layout: a map event, the hero
    /// or a follower. Its runs are kept in the fields of the later layouts
    /// that hold the same members of the object ([`Character::write_0x7d`]);
    /// the fields those builds added are empty.
    fn v200_character(&mut self) -> Result<Character, StateError> {
        let id = self.i32()?;
        let half_tile = (self.i32()?, self.i32()?);
        // then (`u8`, the erased flag the Erase Event command
        // sets).
        let raw_c0_ba = self.raw(names::MF_C4_BE, 4 + 1)?;
        let raw_getters = self.raw(names::GETTERS, 0)?;
        //
        let raw_44 = self.raw(names::MF_W24, 4)?;
        let graphic = self.text16()?;
        //(`i16` each).
        let raw_48_4a = self.raw(names::MF_W44_46, 2 + 2)?;
        let direction = self.i16()?;
        //(`i16`),.
        let raw_4e_56_57 = self.raw(names::MF_W4A_50_51, 2 + 1 + 1)?;
        // Move routes.
        let route_7c = self.capture(names::ROUTE_7C, false, Self::move_route)?;
        let route_90 = self.capture(names::ROUTE_90, false, Self::move_route)?;
        //(`i16` each), then (`i16`, the
        // index of the move route command to run next),. The index sits at [`ROUTE_INDEX_AT`], as the
        // later layouts' does.
        let raw_counters = self.raw(names::MF_COUNTERS, 2 * 4 + 2 + 2 + 3)?;
        // The vector.
        let raw_c4 = self.capture(names::MF_VECTOR_C8, false, Self::skip_vec32)?;
        //
        let raw_a8_words = self.raw(names::MF_TAIL, 2 + 4 * 4 + 4)?;
        let empty = |this: &mut Self, name| this.raw(name, 0);
        Ok(Character {
            id,
            half_tile,
            raw_c0_ba,
            raw_getters,
            raw_44,
            graphic,
            raw_48_4a,
            direction,
            raw_4e_56_57,
            route_7c,
            route_90,
            raw_counters,
            raw_c4,
            raw_a8_words,
            strings_08: empty(self, names::STRINGS_08)?,
            raw_144_50: empty(self, names::W144_50)?,
            maps_1a4: empty(self, names::MAPS_1A4)?,
            raw_78: empty(self, names::W78)?,
            kind: 0,
            raw_interpreter: empty(self, names::INTERPRETER)?,
            raw_11c: empty(self, names::W11C)?,
            raw_flag_d8: empty(self, names::FLAG_D8)?,
        })
    }

    /// The system block, run by run in the order of §D.
    fn system_block(&mut self) -> Result<SystemBlock, StateError> {
        let mut parts = Vec::new();
        macro_rules! raw {
            ($name:expr, $n:expr) => {{
                let raw = self.raw($name, $n)?;
                parts.push(SystemPart::Raw(raw));
            }};
        }
        macro_rules! walk {
            ($name:expr, $text:expr, $walk:expr) => {{
                let raw = self.capture($name, $text, $walk)?;
                parts.push(SystemPart::Raw(raw));
            }};
        }
        raw!("+0x8cc +0x8cd", 1 + 1);
        parts.push(SystemPart::PlayTime(self.i32()?));
        raw!("+0x8d4 +0x8dc", 4 + 4);
        walk!("+0x8e4 records (key, value)", false, |r| r.skip_records(8));
        raw!(WINDOW_WORDS_RUN, 4 * (2 + 9));
        raw!(
            "+0x914 +0x926 +0x928 +0x92a +0x930 +0x932",
            0x12 + 2 + 2 + 6 + 2 + 2
        );
        raw!(FONT_WORDS_RUN, 4 * 9);
        raw!(
            MESSAGE_WORDS_RUN,
            1 + 2 + 4 + 4 + 2 + 2 + 2 + 2 + 4 + 4 + 4 + 1
        );
        raw!("+0x998 … +0x9a8 +0x9ac", 4 * 5 + 1);
        walk!("+0x9b0 strings", true, |r| {
            for _ in 0..r.count()? {
                r.skip_text32()?;
            }
            Ok(())
        });
        walk!("+0x9c8 vector", false, Self::skip_vec32);
        raw!("+0x9d4 … +0x9fc", 4 * 11);
        raw!("+0x978", 2);
        walk!("+0xa04", true, Self::skip_text16);
        walk!("+0xa1c", true, Self::skip_text16);
        parts.push(SystemPart::PlayFrames(self.i32()?));
        raw!(MASTER_VOLUMES_RUN, 3 * 4);
        parts.push(SystemPart::Bgm(self.text16()?));
        raw!(BGM_LEVELS_RUN, 4 * 4);
        walk!("+0x8e4 records (key, str16, 4 words)", true, |r| {
            for _ in 0..r.count()? {
                r.skip(4)?;
                r.skip_text16()?;
                r.skip_words(4)?;
            }
            Ok(())
        });
        walk!("+0xa84", true, Self::skip_text16);
        walk!("+0xa9c", true, Self::skip_text16);
        raw!("+0xafc +0xafd", 2);
        walk!("+0xab4", true, Self::skip_text16);
        walk!("+0xae4", true, Self::skip_text16);
        walk!("+0xacc", true, Self::skip_text16);
        raw!("+0xb00 … +0xb10 +0xb44 … +0xb60", 4 * (5 + 8));
        raw!("+0xb64 +0xb65", 2);
        raw!(
            "+0xb80 +0xb88 +0xb8c +0xb90, 24 words +0xb94 …, +0xc24 +0xc28 +0xc2c +0xc78",
            4 * (4 + 2 * 12 + 4)
        );
        walk!("+0xc30", true, Self::skip_text32);
        walk!("+0xc48 strings", true, |r| {
            for _ in 0..r.count()? {
                r.skip_text32()?;
            }
            Ok(())
        });
        raw!("+0xc7c … +0xc89", 14);
        raw!("+0xc8a permission table", 0x100);
        raw!("+0xd8a +0xd8b +0xd8c", 2 + 4);
        walk!("+0x9bc string sets", true, |r| {
            for _ in 0..r.count()? {
                for _ in 0..r.count()? {
                    r.skip_text32()?;
                }
            }
            Ok(())
        });
        walk!("string pairs", true, |r| {
            for _ in 0..r.count()? {
                r.skip_text32()?;
                r.skip_text32()?;
            }
            Ok(())
        });
        raw!("+0xd9c global +0x984", 3 * 4);
        if self.layout == StateLayout::Version300 {
            raw!("+0xdb0", 4);
        }
        walk!("+0xda0 vector", false, Self::skip_vec32);
        Ok(SystemBlock { parts })
    }

    /// The variable block.
    fn variable_block(&mut self) -> Result<VariableBlock, StateError> {
        let token = self.i32()?;
        let mut map_selves = Vec::new();
        for _ in 0..self.count()? {
            let mut events = Vec::new();
            for _ in 0..self.count()? {
                let n = usize::from(self.u8()?);
                events.push(self.words_vec(n)?);
            }
            map_selves.push(events);
        }
        let mut banks = Vec::new();
        for _ in 0..self.count()? {
            banks.push(self.vec32()?);
        }
        let mut strings = Vec::new();
        for _ in 0..self.count()? {
            strings.push(self.text32()?);
        }
        let mut common_ints = Vec::new();
        for _ in 0..self.count()? {
            let n = usize::from(self.u8()?);
            common_ints.push(self.words_vec(n)?);
        }
        let mut common_strings = Vec::new();
        for _ in 0..self.count()? {
            let mut group = Vec::new();
            for _ in 0..self.u8()? {
                group.push(self.text32()?);
            }
            common_strings.push(group);
        }
        // The `0x7D` store ends with the common strings.
        if self.layout == StateLayout::Version200 {
            return Ok(VariableBlock {
                token,
                map_selves,
                banks,
                strings,
                common_ints,
                common_strings,
                keyed: Vec::new(),
            });
        }
        let n = self.count()?;
        let bytes = self.take(n.checked_mul(5).ok_or(StateError::Truncated)?)?;
        let keyed = bytes
            .as_chunks::<5>()
            .0
            .iter()
            .map(|entry| {
                (
                    i32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]),
                    entry[4],
                )
            })
            .collect();
        Ok(VariableBlock {
            token,
            map_selves,
            banks,
            strings,
            common_ints,
            common_strings,
            keyed,
        })
    }

    /// A picture record, as each build writes it.
    fn picture(&mut self) -> Result<Picture, StateError> {
        let id = self.i32()?;
        let raw_310_311_300 = self.raw("+0x310 +0x311 +0x300", 2 + 2)?;
        let is_text = self.u8()?;
        let is_window = self.u8()?;
        if self.layout == StateLayout::Version200 {
            let text = self.text16()?;
            let rest = self.raw(V200_PICTURE_RUN, V200_PICTURE_REST)?;
            return Ok(Picture::v200(
                id,
                raw_310_311_300,
                [is_text, is_window],
                text,
                rest,
            ));
        }
        let text = if self.layout == StateLayout::Version300 {
            self.text32()?
        } else {
            self.text16()?
        };
        let position = self.words()?;
        let [
            window_w,
            window_h,
            pattern,
            opacity,
            opacity_start,
            word_1f8,
            frames_remaining,
            duration,
        ] = self.words()?;
        let zoom = self.words()?;
        let [angle, angle_start] = self.words()?;
        let raw_240_effects = self.raw(
            "+0x240 … +0x254, colors, command 290 state",
            4 * (6 + 10 + 8),
        )?;
        let raw_2fe_2ff = self.raw("+0x2fe +0x2ff", 2)?;
        let transform = self.u8()?;
        let corners = self.words()?;
        let raw_effects_50 = self.raw("+0x3f8 … +0x4d4 effect and shape words", 4 * 50)?;
        let raw_4e0 = self.capture("+0x4e0 vector of vectors", false, |r| {
            for _ in 0..r.count()? {
                r.skip_vec32()?;
            }
            Ok(())
        })?;
        let raw_52c_548 = self.raw("+0x52c +0x530 +0x538 +0x53c +0x540 +0x544 +0x548", 4 * 7)?;
        let z_order = self.i32()?;
        let raw_564 = self.raw("+0x564", 4)?;
        let raw_flag_37c = if self.layout == StateLayout::Version300Utf8 {
            self.raw("trailing flag +0x37c …", 0)?
        } else {
            self.capture("trailing flag +0x37c …", false, |r| {
                if r.u8()? != 0 {
                    r.skip_words(13)?;
                }
                Ok(())
            })?
        };
        Ok(Picture {
            id,
            raw_310_311_300,
            is_text,
            is_window,
            text,
            position,
            window_size: (window_w, window_h),
            pattern,
            opacity,
            opacity_start,
            word_1f8,
            frames_remaining,
            duration,
            zoom,
            angle,
            angle_start,
            raw_240_effects,
            raw_2fe_2ff,
            transform,
            corners,
            raw_effects_50,
            raw_4e0,
            raw_52c_548,
            z_order,
            raw_564,
            raw_flag_37c,
            raw_7d_rest: self.raw(V200_PICTURE_RUN, 0)?,
        })
    }

    /// A type of the changeable database, in the layout of a `CDataBase.dat`
    /// type. Counts are bounded as the database parser bounds them.
    fn cdb_type(&mut self) -> Result<CdbType, StateError> {
        if self.take(4)? != DATABASE_TYPE_SEPARATOR {
            return Err(StateError::Malformed);
        }
        let unknown1 = self.u32()?;
        let fields = self.count()?;
        if fields > MAX_FIELDS {
            return Err(StateError::Malformed);
        }
        let unknown2 = if unknown1 == DATABASE_STRING_INDICATOR {
            Some(self.text32()?)
        } else {
            None
        };
        let index_infos: Vec<u32> = self
            .words_vec(fields)?
            .into_iter()
            .map(i32::cast_unsigned)
            .collect();
        let int_count = index_infos
            .iter()
            .filter(|&&info| info < FIELD_STRING_BASE)
            .count();
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`int_count` counts a subset of `index_infos`, so it is at most its length"
        )]
        let string_count = index_infos.len() - int_count;
        let row_count = self.count()?;
        if row_count > MAX_ROWS {
            return Err(StateError::Malformed);
        }
        let mut rows = Vec::new();
        for _ in 0..row_count {
            let ints = self.words_vec(int_count)?;
            let mut strings = Vec::new();
            for _ in 0..string_count {
                strings.push(self.text32()?);
            }
            rows.push(CdbRow { ints, strings });
        }
        Ok(CdbType {
            unknown1,
            unknown2,
            index_infos,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use pretty_assertions::assert_eq;

    /// A `0x7D` record that holds the volume and the pitch but not the third word after the
    /// music's text is left as it is (it used to panic).
    #[test]
    fn a_v200_record_without_the_third_music_word_is_not_rewritten() {
        let music = V200Music {
            at: 1,
            text: RawText(b"a\0".to_vec()),
            words_at: 5,
            volume: 50,
            pitch: 100,
        };
        let file = RawText(b"bb\0".to_vec());
        let mut record = vec![9, 2, 0, b'a', 0];
        record.extend(50i32.to_le_bytes());
        record.extend(100i32.to_le_bytes());
        assert_eq!(music.rewritten(&record, &file, None), None);
        record.extend([1, 2, 3, 4]);
        let mut expected = vec![9, 3, 0, b'b', b'b', 0];
        expected.extend(7i32.to_le_bytes());
        expected.extend(8i32.to_le_bytes());
        expected.extend([1, 2, 3, 4]);
        assert_eq!(
            music.rewritten(&record, &file, Some((7, 8))),
            Some(expected)
        );
    }

    #[test]
    fn a_word_run_is_all_or_none() {
        let mut bytes = [1u8, 0, 0, 0, 2, 0, 0, 0, 3];
        assert_eq!(
            word_run(&bytes, 0, 2),
            Some(&[[1, 0, 0, 0], [2, 0, 0, 0]][..])
        );
        assert_eq!(
            word_run(&bytes, 1, 2),
            Some(&[[0, 0, 0, 2], [0, 0, 0, 3]][..])
        );
        assert_eq!(word_run(&bytes, 0, 3), None);
        assert_eq!(word_run(&bytes, usize::MAX, 1), None);
        assert_eq!(word_run(&bytes, 0, usize::MAX), None);
        assert!(word_run_mut(&mut bytes, 6, 1).is_none());
        assert!(word_run_mut(&mut bytes, 5, 1).is_some());
        assert!(word_run_mut(&mut bytes, 9, 0).is_some());
    }

    /// The `0x7D` record holds the fog (system variables 61 to 65) as five `i32` from byte 110.
    #[test]
    fn the_v200_system_record_gives_the_fog_variables_at_bytes_110_to_126() {
        let record = |len: usize| {
            let mut bytes = vec![0u8; len];
            for (n, value) in [-1, 20, -30, 1, 255].into_iter().enumerate() {
                if let Some(at) = bytes.get_mut(110 + 4 * n..114 + 4 * n) {
                    at.copy_from_slice(&i32::to_le_bytes(value));
                }
            }
            SystemBlock {
                parts: vec![SystemPart::Raw(Raw {
                    name: V200_SYSTEM_RUN,
                    bytes,
                    text: false,
                })],
            }
        };
        let values: std::collections::BTreeMap<u32, i32> =
            record(338).system_variables().into_iter().collect();
        assert_eq!(
            [61, 62, 63, 64, 65].map(|n| values.get(&n).copied()),
            [-1, 20, -30, 1, 255].map(Some)
        );
        // A record too short to hold all five gives none of them.
        let short: Vec<u32> = record(126)
            .system_variables()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert!(short.iter().all(|n| *n < 61), "{short:?}");
    }

    /// The `0x7D` record holds the key repeat's waits as `i32` at bytes 133 and 137.
    #[test]
    fn the_v200_system_record_gives_the_key_repeat_waits_at_bytes_133_and_137() {
        let block = |len: usize| {
            let mut bytes = vec![0u8; len];
            bytes[133..137].copy_from_slice(&24i32.to_le_bytes());
            bytes[137..141].copy_from_slice(&(-7i32).to_le_bytes());
            SystemBlock {
                parts: vec![SystemPart::Raw(Raw {
                    name: V200_SYSTEM_RUN,
                    bytes,
                    text: false,
                })],
            }
        };
        let values: std::collections::BTreeMap<u32, i32> =
            block(338).system_variables().into_iter().collect();
        assert_eq!(values.get(&15), Some(&24));
        assert_eq!(values.get(&16), Some(&-7));
        // A record that ends inside the second word gives only the first.
        let values: std::collections::BTreeMap<u32, i32> =
            block(141).system_variables().into_iter().collect();
        assert_eq!((values.get(&15), values.get(&16)), (Some(&24), Some(&-7)));
        let mut short = block(141);
        if let SystemPart::Raw(raw) = &mut short.parts[0] {
            raw.bytes.truncate(139);
        }
        let values: std::collections::BTreeMap<u32, i32> =
            short.system_variables().into_iter().collect();
        assert_eq!((values.get(&15), values.get(&16)), (Some(&24), None));
    }

    #[test]
    fn the_system_block_gives_the_system_variables_it_holds() {
        let run = |name: &'static str, bytes: Vec<u8>| {
            SystemPart::Raw(Raw {
                name,
                bytes,
                text: false,
            })
        };
        let mut window = vec![0u8; 44];
        for (n, value) in [
            (2, 1),
            (3, 20),
            (4, 172),
            (5, 160),
            (6, 70),
            (7, 3),
            (8, 4),
            (9, 5),
            (10, 6),
        ] {
            window[4 * n..4 * n + 4].copy_from_slice(&i32::to_le_bytes(value));
        }
        let mut message = vec![0u8; 32];
        message[3..7].copy_from_slice(&16i32.to_le_bytes());
        message[7..11].copy_from_slice(&5i32.to_le_bytes());
        message[11..13].copy_from_slice(&(-160i16).to_le_bytes());
        message[13..15].copy_from_slice(&60i16.to_le_bytes());
        message[19..23].copy_from_slice(&9i32.to_le_bytes());
        message[23..27].copy_from_slice(&11i32.to_le_bytes());
        message[27..31].copy_from_slice(&10i32.to_le_bytes());
        message[31] = 0xff;
        let block = SystemBlock {
            parts: vec![
                run(WINDOW_WORDS_RUN, window),
                run(FONT_WORDS_RUN, 24i32.to_le_bytes().to_vec()),
                run(MESSAGE_WORDS_RUN, message),
            ],
        };
        let values: std::collections::BTreeMap<u32, i32> =
            block.system_variables().into_iter().collect();
        // The getter's switch table: 10 is and 11 is, 15 and 16 are, 17..=19.
        let want = [
            (0, 1),
            (1, 20),
            (2, 172),
            (3, 160),
            (4, 70),
            (5, -160),
            (6, 60),
            (7, 6),
            (8, 24),
            (9, 9),
            (10, 10),
            (11, 11),
            (14, -1),
            (15, 16),
            (16, 5),
            (17, 3),
            (18, 4),
            (19, 5),
        ];
        assert_eq!(values, want.into_iter().collect());

        // A missing or short run leaves its variables out.
        let short = SystemBlock {
            parts: vec![run(WINDOW_WORDS_RUN, vec![0; 12])],
        };
        assert_eq!(short.system_variables(), [(0, 0)]);
        assert!(SystemBlock { parts: vec![] }.system_variables().is_empty());
    }

    #[test]
    fn the_master_volume_words_are_system_variables_100_to_102() {
        let mut stream =
            NativeStream::fresh(StateLayout::Version300, WolfEncoding::ShiftJis, None).unwrap();
        let held = |stream: &NativeStream| -> std::collections::BTreeMap<u32, i32> {
            stream.system.system_variables().into_iter().collect()
        };
        for (n, value) in [(100, 90), (101, -5), (102, 123_456)] {
            assert!(stream.system.set_system_variable(n, value), "{n}");
        }
        let reread = NativeStream::parse(&stream.write(), StateLayout::Version300).unwrap();
        let values = held(&reread);
        assert_eq!(
            [100, 101, 102].map(|n| values.get(&n).copied()),
            [Some(90), Some(-5), Some(123_456)]
        );
        // Patching one variable changes only its four bytes of the stream.
        let before = stream.write();
        assert!(stream.system.set_system_variable(101, 7));
        let after = stream.write();
        assert_eq!(before.len(), after.len());
        let changed: Vec<usize> = (0..before.len())
            .filter(|&i| before[i] != after[i])
            .collect();
        assert!(!changed.is_empty() && changed.len() <= 4, "{changed:?}");
        assert_eq!(
            held(&NativeStream::parse(&after, StateLayout::Version300).unwrap())[&101],
            7
        );
        // A variable the block does not hold is refused.
        assert!(!stream.system.set_system_variable(13, 1));
        assert_eq!(stream.write(), after);
    }

    #[test]
    fn a_0x7d_record_takes_its_fog_window_key_repeat_and_play_time_words() {
        let mut stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
        let written = [
            (61, 3),
            (65, 200),
            (1, 11),
            (4, 44),
            (15, 9),
            (16, 8),
            (29, 99),
            (37, -2),
        ];
        for (n, value) in written {
            assert!(stream.system.set_system_variable(n, value), "{n}");
        }
        let reread = NativeStream::parse(&stream.write(), StateLayout::Version200).unwrap();
        let values: std::collections::BTreeMap<u32, i32> =
            reread.system.system_variables().into_iter().collect();
        for (n, value) in written.into_iter().filter(|&(n, _)| n != 29) {
            assert_eq!(values.get(&n), Some(&value), "{n}");
        }
        assert_eq!(reread.system.play_seconds(), Some(99));
        // The volumes are not in a `0x7D` record.
        assert!(!stream.system.set_system_variable(100, 1));
    }

    #[test]
    fn the_0x978_word_gives_the_follower_spacing_in_the_224_and_300_layouts() {
        for layout in [StateLayout::Version224, StateLayout::Version300] {
            let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
            let mut found = false;
            for part in &mut stream.system.parts {
                if let SystemPart::Raw(raw) = part
                    && raw.name == "+0x978"
                {
                    raw.bytes[..2].copy_from_slice(&(-3i16).to_le_bytes());
                    found = true;
                }
            }
            assert!(found, "{layout:?}");
            assert!(
                stream
                    .system
                    .system_variables()
                    .contains(&(SYSTEM_FOLLOWER_SPACING, -3)),
                "{layout:?}"
            );
        }
    }

    #[test]
    fn the_0x954_word_gives_the_follower_spacing_in_the_0x7d_layout() {
        let mut stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
        for value in [4i16, 2, -3] {
            let mut found = false;
            for part in &mut stream.system.parts {
                if let SystemPart::Raw(raw) = part
                    && raw.name == V200_SYSTEM_RUN
                    && let Some(at) = v200_follower_spacing_at(&raw.bytes)
                {
                    raw.bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
                    found = true;
                }
            }
            assert!(found);
            let values = stream.system.system_variables();
            assert!(values.contains(&(SYSTEM_FOLLOWER_SPACING, i32::from(value))));
            // Written and read back through the stream.
            let reread = NativeStream::parse(&stream.write(), StateLayout::Version200).unwrap();
            assert!(
                reread
                    .system
                    .system_variables()
                    .contains(&(SYSTEM_FOLLOWER_SPACING, i32::from(value)))
            );
        }
    }

    #[test]
    fn raw_text_keeps_its_bytes_and_decodes_up_to_the_terminator() {
        let text = RawText::from_text("CharaChip/a.png", WolfEncoding::Utf8);
        assert_eq!(text.0.last(), Some(&0));
        assert_eq!(text.text(WolfEncoding::Utf8), "CharaChip/a.png");
        // Bytes after the terminator are kept but not read.
        let padded = RawText(b"ab\0cd\0".to_vec());
        assert_eq!(padded.text(WolfEncoding::Utf8), "ab");
        assert_eq!(padded.0.len(), 6);
        let sjis = RawText::from_text("マップ", WolfEncoding::ShiftJis);
        assert_eq!(sjis.0, [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76, 0]);
        assert_eq!(sjis.text(WolfEncoding::ShiftJis), "マップ");
    }

    #[test]
    fn a_cdb_record_reads_the_same_in_the_stream_and_in_the_database_parser() {
        let mut record = DATABASE_TYPE_SEPARATOR.to_vec();
        record.extend_from_slice(&7u32.to_le_bytes());
        record.extend_from_slice(&3u32.to_le_bytes());
        for info in [1000u32, 2000, 1001] {
            record.extend_from_slice(&info.to_le_bytes());
        }
        record.extend_from_slice(&2u32.to_le_bytes());
        for row in 0..2i32 {
            record.extend_from_slice(&row.to_le_bytes());
            record.extend_from_slice(&(row + 10).to_le_bytes());
            record.extend_from_slice(&3u32.to_le_bytes());
            record.extend_from_slice(b"ab\0");
        }
        let mut reader = StateReader::new(&record, StateLayout::Version224);
        let ty = reader.cdb_type().expect("record");
        assert!(reader.rest.is_empty());
        let mut cursor = Cursor::new(&record);
        let from_parser =
            DbTypeDat::read(&mut cursor, WolfEncoding::Utf8).expect("database parser");
        assert_eq!(usize::try_from(cursor.position()), Ok(record.len()));
        assert_eq!(ty.decode(WolfEncoding::Utf8), from_parser);
        let mut w = StreamWriter::new(false);
        ty.write(&mut w);
        assert_eq!(w.out, record);
    }

    /// `groups` as the header maps store a value: `u16 outer`, then per group
    /// `u16 inner` and `inner` words.
    fn push_groups(bytes: &mut Vec<u8>, groups: &[&[i32]]) {
        bytes.extend_from_slice(&u16::try_from(groups.len()).unwrap().to_le_bytes());
        for group in groups {
            bytes.extend_from_slice(&u16::try_from(group.len()).unwrap().to_le_bytes());
            for word in *group {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
    }

    /// The two header maps with one entry each: the first keyed by a `u32`,
    /// the second by a name only, with no key before it.
    fn header_map_bytes() -> Vec<u8> {
        let mut bytes = 1i32.to_le_bytes().to_vec(); // n1
        bytes.extend_from_slice(&7u32.to_le_bytes()); // the key
        push_groups(&mut bytes, &[&[10, 11], &[]]);
        bytes.extend_from_slice(&1i32.to_le_bytes()); // n2
        bytes.extend_from_slice(&3i32.to_le_bytes()); // the name's length, terminator included
        bytes.extend_from_slice(b"ab\0");
        push_groups(&mut bytes, &[&[-5]]);
        bytes
    }

    #[test]
    fn the_second_header_map_has_a_name_and_no_key() {
        let bytes = header_map_bytes();
        let mut reader = StateReader::new(&bytes, StateLayout::Version224);
        let maps = reader.header_maps().expect("two maps");
        assert!(reader.rest.is_empty(), "{} bytes left", reader.rest.len());
        assert_eq!(
            maps.by_key,
            [HeaderEntry {
                key: HeaderKey::Key(7),
                groups: vec![vec![10, 11], vec![]],
            }]
        );
        assert_eq!(
            maps.by_name,
            [HeaderEntry {
                key: HeaderKey::Name(RawText(b"ab\0".to_vec())),
                groups: vec![vec![-5]],
            }]
        );
        let mut w = StreamWriter::new(false);
        maps.write(&mut w);
        assert_eq!(w.out, bytes);
    }

    #[test]
    fn a_cdb_record_with_too_many_rows_is_malformed() {
        let mut record = DATABASE_TYPE_SEPARATOR.to_vec();
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut reader = StateReader::new(&record, StateLayout::Version224);
        assert_eq!(reader.cdb_type().unwrap_err(), StateError::Malformed);
    }

    const BUILT_LAYOUTS: [StateLayout; 3] = [
        StateLayout::Version300Utf8,
        StateLayout::Version224,
        StateLayout::Version300,
    ];

    #[test]
    fn a_fresh_stream_reads_back_as_itself_in_every_decoded_layout() {
        for layout in BUILT_LAYOUTS {
            for encoding in [WolfEncoding::ShiftJis, WolfEncoding::Utf8] {
                let fresh = NativeStream::fresh(layout, encoding, None).expect("a fresh stream");
                let bytes = fresh.write();
                let parsed = NativeStream::parse(&bytes, layout)
                    .unwrap_or_else(|e| panic!("{layout:?} does not parse: {e}"));
                assert_eq!(parsed, fresh, "{layout:?}");
                assert_eq!(parsed.write(), bytes, "{layout:?}");
            }
        }
    }

    #[test]
    fn a_0x7d_record_reads_and_writes_its_music() {
        let mut stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
        assert_eq!(stream.system.bgm(), Some(RawText(vec![0])));
        let before = stream.write().len();
        let file = RawText::from_text("BGM/town.ogg", WolfEncoding::ShiftJis);
        stream.system.set_v200_music(file.clone(), Some((50, 120)));
        assert_eq!(stream.system.bgm(), Some(file.clone()));
        assert_eq!(
            stream.system.bgm_levels(),
            Some(BgmLevels {
                volume: 50,
                pitch: 120,
                pan: 0
            })
        );
        let bytes = stream.write();
        assert_eq!(bytes.len(), before + file.0.len() - 1);
        let parsed = NativeStream::parse(&bytes, StateLayout::Version200).unwrap();
        assert_eq!(parsed, stream);
        assert_eq!(parsed.system.bgm(), Some(file));
    }

    #[test]
    fn the_fresh_v300_utf8_stream_is_the_size_the_spec_measured() {
        // "Stage E7n": 6,688 bytes, the container's closing `0x19` among them.
        let stream =
            NativeStream::fresh(StateLayout::Version300Utf8, WolfEncoding::Utf8, None).unwrap();
        assert_eq!(stream.write().len(), 6688);
    }

    #[test]
    fn a_fresh_stream_holds_the_invariants_of_a_game_at_its_first_frame() {
        for layout in BUILT_LAYOUTS {
            let stream = NativeStream::fresh(layout, WolfEncoding::Utf8, None).unwrap();
            assert_eq!(stream.map.id, -1, "{layout:?}");
            assert_eq!(stream.map.autotile_chips.len(), AUTOTILE_CHIPS);
            assert_eq!(stream.system.play_seconds(), Some(0), "{layout:?}");
            assert_eq!(stream.system.play_frames(), Some(0), "{layout:?}");
            assert_eq!(
                stream.system.bgm().map(|b| b.text(WolfEncoding::Utf8)),
                Some(String::new())
            );
            // The levels of a save with no music playing: the UTF-8 3.x game's block
            // holds 0 for the volume and the pitch, the others 100 and 0.
            let (volume, pitch) = if layout == StateLayout::Version300Utf8 {
                (0, 0)
            } else {
                (100, 0)
            };
            assert_eq!(
                stream.system.bgm_levels(),
                Some(BgmLevels {
                    volume,
                    pitch,
                    pan: 0
                }),
                "{layout:?}"
            );
            let hero = &stream.hero_block.hero;
            assert_eq!((hero.id, hero.direction), (-2, 2), "{layout:?}");
            let ids: Vec<_> = stream.hero_block.followers.iter().map(|c| c.id).collect();
            assert_eq!(ids, [-3, -4, -5, -6, -7], "{layout:?}");
            assert_eq!(stream.hero_block.raw_128.bytes.len(), 404);
            assert_eq!(stream.variables.token, 0x2eea_2b64);
            assert_eq!(stream.variables.banks.len(), 10);
            assert!(stream.variables.banks.iter().flatten().all(|&v| v == 0));
            assert_eq!(
                stream.hero_block.hero.raw_flag_d8.bytes.len(),
                if layout.has_extended_characters() {
                    33
                } else {
                    0
                },
                "{layout:?}"
            );
            assert!(stream.cdb.is_empty() && stream.pictures.is_empty());
        }
    }

    #[test]
    fn a_fresh_v200_stream_reads_back_as_itself() {
        for encoding in [WolfEncoding::ShiftJis, WolfEncoding::Utf8] {
            let fresh = NativeStream::fresh(StateLayout::Version200, encoding, None)
                .expect("a fresh 0x7D stream");
            let bytes = fresh.write();
            let parsed = NativeStream::parse(&bytes, StateLayout::Version200)
                .unwrap_or_else(|e| panic!("0x7D does not parse: {e}"));
            assert_eq!(parsed, fresh);
            assert_eq!(parsed.write(), bytes);
            // Record 7 is one zero byte, then the container's closing delimiter.
            assert_eq!(bytes.last_chunk::<2>(), Some(&[0, CONTAINER_TRAILER]));
        }
    }

    #[test]
    fn a_fresh_v200_stream_holds_the_invariants_of_its_layout() {
        let stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::Utf8, None).unwrap();
        assert_eq!(stream.layout, StateLayout::Version200);
        // No header maps; a sentinel map of 15 auto-tile chips, no tiles.
        assert_eq!(stream.header_maps, HeaderMaps::default());
        assert_eq!(stream.map.id, -1);
        assert_eq!(stream.map.autotile_chips.len(), V200_AUTOTILES);
        assert!(stream.map.tiles.is_empty());
        // The variable store ends with the common strings: no keyed table.
        assert!(stream.variables.keyed.is_empty());
        assert_eq!(stream.variables.banks.len(), 10);
        let hero = &stream.hero_block.hero;
        assert_eq!((hero.id, hero.direction), (-2, 2));
        let ids: Vec<_> = stream.hero_block.followers.iter().map(|c| c.id).collect();
        assert_eq!(ids, [-3, -4, -5, -6, -7]);
        assert_eq!(stream.hero_block.raw_128.bytes.len(), 404);
        // The layout has no record list and no pair lists in the party.
        assert!(stream.list.is_empty() && stream.hero_block.raw_188_194.bytes.is_empty());
        assert!(stream.pictures.is_empty() && stream.cdb.is_empty());
        assert_eq!(stream.trailer, [CONTAINER_TRAILER]);
    }

    #[test]
    fn a_v200_character_is_the_shorter_record_of_its_layout() {
        let stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::Utf8, None).unwrap();
        // 12 bytes of id and position, 5 + 4, the graphic (`u16`
        // length, here the terminator alone), 4 + 2 + 4, two move routes of
        // 10 bytes, 15, an empty vector (4) and 22.
        let hero = &stream.hero_block.hero;
        let mut w = StreamWriter::new(false);
        hero.write_0x7d(&mut w);
        assert_eq!(
            w.out.len(),
            12 + 5 + 4 + (2 + 1) + 4 + 2 + 4 + 10 + 10 + 15 + 4 + 22
        );
        let mut reader = StateReader::new(&w.out, StateLayout::Version200);
        assert_eq!(reader.v200_character().unwrap(), *hero);
        assert!(reader.rest.is_empty());
    }

    #[test]
    fn a_v200_stream_with_events_and_a_picture_reads_back_as_itself() {
        let mut stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
        stream.map.id = 4;
        stream.map.size = (2, 2, V200_LAYERS);
        stream.map.tiles = (0..2 * 2 * 3).collect();
        stream.map.tag_table = vec![0, 1, 2];
        let mut event = stream.hero_block.hero.clone();
        event.id = 0;
        event.half_tile = (28, 12);
        stream.map.events = vec![MapEvent {
            character: event,
            tail: None,
        }];
        // A picture record: the id, 4 bytes, the two flags, the text, the rest.
        let mut record = 500i32.to_le_bytes().to_vec();
        record.extend([0, 0, 1, 0, 0, 0]);
        record.extend(10u16.to_le_bytes());
        record.extend(b"Fog/a.png\0");
        record.extend([7; V200_PICTURE_REST]);
        stream.pictures = vec![Picture::from_record(&record, StateLayout::Version200).unwrap()];
        assert_eq!(stream.pictures[0].record(StateLayout::Version200), record);
        let bytes = stream.write();
        let parsed = NativeStream::parse(&bytes, StateLayout::Version200).unwrap();
        assert_eq!(parsed, stream);
        assert_eq!(parsed.write(), bytes);
    }

    #[test]
    fn every_truncation_of_a_fresh_v200_stream_is_an_error() {
        let bytes = NativeStream::fresh(StateLayout::Version200, WolfEncoding::Utf8, None)
            .unwrap()
            .write();
        // The last byte is the container's trailer, which a stream may lack.
        for n in 0..bytes.len() - 1 {
            assert!(
                NativeStream::parse(&bytes[..n], StateLayout::Version200).is_err(),
                "{n} bytes parse"
            );
        }
    }

    #[test]
    fn a_fresh_stream_takes_the_bank_capacities_the_game_declares() {
        let banks = |layout, declared: Option<&[usize]>| {
            let stream = NativeStream::fresh(layout, WolfEncoding::Utf8, declared).unwrap();
            let lengths: Vec<_> = stream.variables.banks.iter().map(Vec::len).collect();
            // Whatever the banks, the stream still reads back as itself.
            let bytes = stream.write();
            assert_eq!(NativeStream::parse(&bytes, layout).unwrap(), stream);
            lengths
        };
        for layout in BUILT_LAYOUTS {
            // A bank of no entries holds one; more than ten are not read.
            assert_eq!(
                banks(layout, Some(&[0, 3, 1, 1, 1, 1, 1, 1, 1, 2, 99])),
                [1, 3, 1, 1, 1, 1, 1, 1, 1, 2],
                "{layout:?}"
            );
            // Fewer than ten leaves the build's.
            assert_eq!(
                banks(layout, Some(&[50, 10])),
                banks(layout, None),
                "{layout:?}"
            );
        }
        assert_eq!(
            banks(StateLayout::Version224, None),
            [18, 4, 5, 4, 1, 1, 1, 1, 1, 10]
        );
        assert_eq!(
            banks(StateLayout::Version300Utf8, None),
            [999, 1, 1, 1, 1, 1, 1, 1, 1, 1]
        );
    }
}
