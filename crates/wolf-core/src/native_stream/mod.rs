//! The decoded state stream of a Game.exe save as a typed, lossless tree.
//!
//! [`NativeStream::parse`] reads the whole stream in the layout the header record's version magic
//! picks ([`StateLayout`]); [`NativeStream::write`] gives the same bytes back. A field the spec
//! names is typed. Every other field is kept as the bytes the stream holds ([`Raw`]), at its place
//! and named by a placeholder (`+0x...`), so a later decode replaces one `Raw` by typed fields
//! without touching the rest. The stream carries no tags, so one description of its order serves
//! both ways: the parse below is the only walker of the layouts, and `native_state` / `native_tail`
//! of [`crate::save::NativeSave`] are projections of it.
//!
//! Strings are kept as stored ([`RawText`]: the bytes of the game's text
//! encoding, the terminator among them), so a round trip needs no encoding
//! and loses nothing.

use wolf_parsers::database::{
    DATABASE_STRING_INDICATOR, DATABASE_TYPE_SEPARATOR, DbRawDataRow, DbTypeDat, DbValueIndex,
    MAX_FIELDS, MAX_ROWS, row_value_counts,
};
use wolf_parsers::text::{WolfEncoding, WolfString, encode_shift_jis};

use crate::native_fresh_templates::{V200_SYSTEM, V224_SYSTEM, V300_SYSTEM, V300_UTF8_SYSTEM};
use crate::save::{
    BgmLevels, SYSTEM_PLAY_TIME, StateError, StateLayout, V200_LATE_MAGIC, V220_MAGIC,
};
use crate::screen::MapZoom;
use crate::system_info::{
    SYSTEM_FOLLOWER_SPACING, SYSTEM_HERO_SHADOW, SYSTEM_KEY_REPEAT_FIRST, SYSTEM_KEY_REPEAT_NEXT,
};
use crate::variables::DEFAULT_SCREEN;

mod reader;
pub(crate) use self::reader::*;
mod codec;
use self::codec::*;
mod system;
pub use self::system::*;
mod character;
mod picture;
mod v200;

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
const FRESH_RANDOM_STATE: i32 = 0x2eea_2b64;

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
/// The layers of a map record that holds no layer count ([`Gates::map_layers`]).
const GATED_MAP_LAYERS: u32 = 3;

/// The eight bytes a `0x80` stream's system record ends with beyond a `0x7D` one (two
/// little-endian words, `5` or `10` by screen width and `0`), right before the variable
/// block's generator state.
const V200_LATE_SYSTEM_TAIL: [u8; 8] = [5, 0, 0, 0, 0, 0, 0, 0];
/// The bytes of one of those words; a `0x7F` record holds one.
const V220_SYSTEM_WORD: usize = 4;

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

/// The fields of the layouts after `0x7D` that the builds before the `0x9E` one (v3.05 to
/// v3.651, version magics `0x8A..=0x9C`) write shorter or not at all: which of them a stream
/// of `magic` holds, and how long. Read and written the same way, so a stream of any of those
/// magics round-trips. The layout `0x7D` is not gated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gates {
    /// The layout the stream is read in.
    pub(crate) layout: StateLayout,
    /// The version magic of the header record.
    pub(crate) magic: u16,
}

impl Gates {
    /// The two header maps (§A), from `0x93`.
    pub(crate) fn header_maps(self) -> bool {
        self.magic >= 0x93
    }

    /// The map record's layer count word, from `0x93`: Game.exe presets [`GATED_MAP_LAYERS`] and
    /// reads the word only for a later build, so a `0x91` or `0x92` map record goes from the height
    /// straight to the tiles.
    pub(crate) fn map_layers(self) -> bool {
        self.magic >= 0x93
    }

    /// The record list between the pictures and the `0x6f` marker, its count included, from `0x93`:
    /// Game.exe tests the magic at both places, so in an older save the marker follows the
    /// pictures.
    pub(crate) fn record_list(self) -> bool {
        self.magic >= 0x93
    }

    /// The tail after a map event, from `0x9C` in the layouts with extended characters.
    pub(crate) fn event_tail(self) -> bool {
        self.magic >= 0x9C && self.layout.has_extended_characters()
    }

    /// The system block's string sets, from `0x92`.
    pub(crate) fn string_sets(self) -> bool {
        self.magic >= 0x92
    }

    /// The system block's string pairs and vector, from `0x93`.
    pub(crate) fn string_pairs(self) -> bool {
        self.magic >= 0x93
    }

    /// The bytes of the system block's global run: none before `0x93`, one
    /// word to `0x96`, two to `0x98`, three from `0x99`.
    pub(crate) fn global_984_len(self) -> usize {
        match self.magic {
            0..=0x92 => 0,
            0x93..=0x96 => 4,
            0x97 | 0x98 => 2 * 4,
            _ => 3 * 4,
        }
    }

    /// The variable block's keyed table, from `0x95`.
    pub(crate) fn keyed(self) -> bool {
        self.magic >= 0x95
    }

    /// Whether the system block's two background-sound tables are counted lists of
    /// keyed records: from `0x93`. Before, the numbers table is one word (channel 0's) and the
    /// sounds table one uncounted entry of a name and three words
    ///.
    pub(crate) fn counted_bgs(self) -> bool {
        self.magic >= 0x93
    }

    /// The bytes of the music's level words ([`BGM_LEVELS_RUN`]): three, the fourth (the pan)
    /// from `0x93`.
    pub(crate) fn bgm_levels_len(self) -> usize {
        if self.magic >= 0x93 { 4 * 4 } else { 3 * 4 }
    }

    /// The bytes of the system block's run and its permission table: from
    /// `0x8D`.
    pub(crate) fn c7c_len(self) -> usize {
        if self.magic >= 0x8D { 14 } else { 0 }
    }

    /// The bytes of the permission table: from `0x8D`.
    pub(crate) fn permission_table_len(self) -> usize {
        if self.magic >= 0x8D { 0x100 } else { 0 }
    }

    /// The bytes of the run: the two bytes from `0x8D`, the word from
    /// `0x8E`.
    pub(crate) fn d8a_len(self) -> usize {
        match self.magic {
            0..=0x8C => 0,
            0x8D => 2,
            _ => 2 + 4,
        }
    }

    /// The bytes of a character's two computed words ([`names::GETTERS`]): from `0x9E`, whatever
    /// the layout (Game.exe reads them only past `0x9D`).
    pub(crate) fn getters_len(self) -> usize {
        if self.magic >= 0x9E { 8 } else { 0 }
    }

    /// The bytes of a character's [`names::A8_WORDS`] run: 2 bytes from `0x70`, 16 from
    /// `0x73`, 4 from `0x78` and 12 from `0x85`, so 34 for every v3 build (`0x8A` on).
    pub(crate) fn a8_words_len(self) -> usize {
        2 + 32
    }

    /// Whether a character's string table gives each string a 4-byte key first: from `0x93`;
    /// before, its entries are bare strings.
    pub(crate) fn string_keys(self) -> bool {
        self.magic >= 0x93
    }

    /// The bytes of a character's [`names::W144_50`] run: 13, 4 more from `0x8B` and 4 more
    /// from `0x8C`.
    pub(crate) fn w144_50_len(self) -> usize {
        match self.magic {
            0..=0x8A => 4 + 1 + 4 + 4,
            0x8B => 4 + 1 + 4 + 4 + 4,
            _ => 4 + 1 + 4 + 4 + 4 + 4,
        }
    }

    /// Whether a character holds its four integer maps ([`names::MAPS_1A4`]): from `0x93`.
    pub(crate) fn int_maps(self) -> bool {
        self.magic >= 0x93
    }

    /// The bytes of a character's word: from `0x94`.
    pub(crate) fn raw_78_len(self) -> usize {
        if self.magic >= 0x94 { 4 } else { 0 }
    }

    /// Whether a character holds its kind (and, for kind 1, the interpreter words): from
    /// `0x96`; an earlier build's characters are all of kind 0.
    pub(crate) fn kind(self) -> bool {
        self.magic >= 0x96
    }

    /// The bytes of a character's word: from `0x98`.
    pub(crate) fn raw_11c_len(self) -> usize {
        if self.magic >= 0x98 { 4 } else { 0 }
    }

    /// A character's trailing flag, from `0x9D` in the layouts with extended characters.
    pub(crate) fn flag_d8(self) -> bool {
        self.magic >= 0x9D && self.layout.has_extended_characters()
    }

    /// A picture's z order word, from `0x8F`.
    pub(crate) fn z_order(self) -> bool {
        self.magic >= 0x8F
    }

    /// The bytes of a picture's word: from `0x91`.
    pub(crate) fn raw_564_len(self) -> usize {
        if self.magic >= 0x91 { 4 } else { 0 }
    }

    /// A picture's text has a 32-bit length from `0xA0`; v3.714 (`0x9F`),
    /// of the same layout, still writes a 16-bit one.
    pub(crate) fn long_picture_text(self) -> bool {
        self.layout == StateLayout::Version300 && self.magic >= 0xA0
    }

    /// A picture's start position and the start half of its corners: from `0x9A`. A build before keeps none; a load takes start =
    /// target.
    pub(crate) fn picture_start_place(self) -> bool {
        self.magic >= 0x9A
    }

    /// A picture's start opacity, start zoom and start angle: from `0x9B`. A build before keeps none; a load takes start = target.
    pub(crate) fn picture_start_look(self) -> bool {
        self.magic >= 0x9B
    }

    /// A picture's trailing flag, from `0x9D` outside the `0x9B` layout.
    pub(crate) fn flag_37c(self) -> bool {
        self.magic >= 0x9D && self.layout != StateLayout::Version300Utf8
    }
}

/// The system block's string sets (from version magic `0x92`).
const STRING_SETS_RUN: &str = "+0x9bc string sets";
/// The system block's string pairs (from `0x93`).
const STRING_PAIRS_RUN: &str = "string pairs";
/// The system block's words and the global (none before `0x93`).
const GLOBAL_984_RUN: &str = "+0xd9c global +0x984";
/// The system block's vector (from `0x93`).
const VECTOR_DA0_RUN: &str = "+0xda0 vector";

/// A run of the stream no field of the spec names (yet): its bytes as stored, counts and lengths of
/// the run included, and the names it goes by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raw {
    /// The placeholder offsets (`+0x...`) or the place that name the run.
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

/// A character record (§C): a map event, the hero or a follower. The fields after the first three
/// rows are named by placeholder offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    /// A map event's ID, `-2` for the hero, `-3..=-7` for the followers.
    pub id: i32,
    /// The position in half tiles.
    pub half_tile: (i32, i32),
    /// (`i32`), (`u8`).
    pub raw_c0_ba: Raw,
    /// Two computed words; empty in the `0x9B` layout.
    pub raw_getters: Raw,
    /// The tile of the character's graphic; -1 when it has none.
    pub raw_44: Raw,
    /// The graphic file name (`CharaChip/…png`), `u16` length.
    pub graphic: RawText,
    /// The opacity, then one more word.
    pub raw_48_4a: Raw,
    /// The facing, numpad 1..9.
    pub direction: i16,
    /// The pattern word and two flags, one of them set while a forced route runs.
    pub raw_4e_56_57: Raw,
    /// Move route A, with its command count and commands.
    pub route_7c: Raw,
    /// Move route B.
    pub route_90: Raw,
    /// The movement counters, among them the move speed and the forced route's
    /// next command.
    pub raw_counters: Raw,
    /// The vector, with its count.
    pub raw_c4: Raw,
    /// Kept as read; the meaning is not known.
    pub raw_a8_words: Raw,
    /// The string table, with its `i16` count.
    pub strings_08: Raw,
    /// Later words of the record, among them the screen mask flag.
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
    /// The trailing flag and, when set, the words after it; empty in the `0x9B`
    /// layout.
    pub raw_flag_d8: Raw,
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

/// Where the forced-route flag sits in [`Character::raw_4e_56_57`], after the word.
pub const FORCED_FLAG_AT: usize = 2;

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
/// The other message and choice window variables of that record, as (variable, byte, width): where
/// a Game.exe 2.23 save keeps each variable. 14 is "Show Choice Window?": a title screen that turns
/// it off needs the load to bring it back.
pub(crate) const V200_MESSAGE_FIELDS: [(u32, usize, SystemField); 12] = [
    (0, 26, SystemField::I32),
    (5, 141, SystemField::I16),
    (6, 143, SystemField::I16),
    (7, 58, SystemField::I32),
    (8, 94, SystemField::I32),
    (9, 149, SystemField::I32),
    (10, 157, SystemField::I32),
    (11, 153, SystemField::I32),
    (14, 161, SystemField::I8),
    (17, 46, SystemField::I32),
    (18, 50, SystemField::I32),
    (19, 54, SystemField::I32),
];
/// Where the hero's shadow sits in that record: an `i16` at byte 131, system
/// variable 36, right before the key repeat's waits.
pub(crate) const V200_HERO_SHADOW_AT: usize = V200_KEY_REPEAT_FIRST_AT - 2;
/// Where the key repeat's first wait sits in that record: an `i32` at byte 133, system
/// variable 15.
pub(crate) const V200_KEY_REPEAT_FIRST_AT: usize = 133;
/// Where the key repeat's next wait sits in that record: an `i32` at byte 137, system
/// variable 16.
pub(crate) const V200_KEY_REPEAT_NEXT_AT: usize = 137;
/// The master volumes of that record, system variables 100 (BGM), 101 (BGS) and 102 (SE): three
/// `i32`, right before the music's text, so at no fixed byte.
pub(crate) const V200_MASTER_VOLUME_VARIABLES: [u32; 3] = [100, 101, 102];
/// What a `0x7D` picture holds after its text.
const V200_PICTURE_RUN: &str = "0x7D picture, after the text";

/// The run of the system block that holds the music levels.
pub(crate) const BGM_LEVELS_RUN: &str = "+0xa58 +0xa5c +0xa60 +0xd90";
/// The run of the system block that holds the active background sound channels: the count, then
/// (channel, number) pairs.
const BGS_NUMBERS_RUN: &str = "+0x8e4 records (key, value)";
/// The run that holds them again: the count, then (channel, text, four words) records.
const BGS_SOUNDS_RUN: &str = "+0x8e4 records (key, str16, 4 words)";
/// The system block's 14-byte run ([`Gates::c7c_len`]).
const C7C_RUN: &str = "+0xc7c … +0xc89";
/// The system block's 256-byte permission table ([`Gates::permission_table_len`]).
const PERMISSION_TABLE_RUN: &str = "+0xc8a permission table";
/// The system block's run ([`Gates::d8a_len`]).
const D8A_RUN: &str = "+0xd8a +0xd8b +0xd8c";
/// The run holding the message window words (§D).
const WINDOW_WORDS_RUN: &str = "+0x0 +0x938 +0x8f0 … +0x910";
/// The run holding the font size word (§D).
const FONT_WORDS_RUN: &str = "+0x93c … +0x95c";
/// The run holding the key repeat, message speed and choice words (§D).
pub(crate) const MESSAGE_WORDS_RUN: &str =
    "+0x970 +0x960 +0x964 +0x968 +0x972 +0x974 +0x980 +0x982 +0x988 +0x98c +0x990 +0x994";

/// The run holding the three master volume words (system variables 100
/// to 102).
const MASTER_VOLUMES_RUN: &str = "+0xa34 +0xa38 +0xa3c";

/// The system block (§D).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemBlock {
    /// The runs of the block, in stream order.
    pub parts: Vec<SystemPart>,
}

/// The variable block (§E).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableBlock {
    /// The random generator's state, which a load restores.
    pub random_state: i32,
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
    /// The picture's number.
    pub id: i32,
    /// The record's flags, which also mark a picture that is being erased.
    pub raw_310_311_300: Raw,
    /// A text picture (the nonzero byte as stored).
    pub is_text: u8,
    /// A window picture.
    pub is_window: u8,
    /// The file name, or the text: `u16` length, `i32` in the `0xA0` layout.
    pub text: RawText,
    /// X, Y target, then X, Y start.
    pub position: [i32; 4],
    /// Width and height of a window picture.
    pub window_size: (i32, i32),
    /// The animation pattern.
    pub pattern: i32,
    /// The current opacity.
    pub opacity: i32,
    /// The opacity the fade started from.
    pub opacity_start: i32,
    /// The blend mode's code.
    pub word_1f8: i32,
    /// `-1` for a picture that is not moving.
    pub frames_remaining: i32,
    /// Frames the whole move takes.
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
    /// Drawing order: pictures are drawn by ascending order, then number.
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

/// A record of the record list: one write of the screen-mask history (command 290, target 3).
/// Empty in every real save we have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    /// The mask image drawn; empty for a fill.
    pub name: RawText,
    /// A draw: its left, its top and `0` (shows) or `1` (hides). A fill: `-9999`, `-1` and the
    /// byte filled (`0` shows, `0xFF` hides).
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
    /// `1000..=1999`: integer slot `info - 1000`; `2000..=2999`: string slot `info - 2000`; any
    /// other value: no slot, so a row holds nothing for the field.
    pub index_infos: Vec<u32>,
    /// The type's rows.
    pub rows: Vec<CdbRow>,
}

/// The whole decoded state stream (`NativeSave::state`), section by section in
/// the order of "Top level".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeStream {
    /// The layout the stream was read in.
    pub layout: StateLayout,
    /// The version magic of the save's header record, which picks the fields of the layout
    /// the build writes ([`StateLayout::version_magic`] unless told otherwise).
    pub version_magic: u16,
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
    /// The record list (the screen-mask history), from `0x93`; empty in an older save.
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
    pub fn fresh(
        layout: StateLayout,
        encoding: WolfEncoding,
        custom_banks: Option<&[usize]>,
    ) -> Result<Self, StateError> {
        let (system, mut banks, words_1eb0) = fresh_tables(layout);
        if let Some(declared) = custom_banks.and_then(|banks| banks.first_chunk::<10>()) {
            banks = declared.iter().map(|&n| n.max(1)).collect();
        }
        let mut reader = StateReader::new(system, layout);
        let system = if layout == StateLayout::Version200 {
            reader.v200_system()?
        } else {
            reader.system_block()?
        };
        if !reader.rest.is_empty() {
            return Err(StateError::Malformed);
        }
        Ok(Self {
            layout,
            version_magic: layout.version_magic(),
            header_maps: HeaderMaps::default(),
            map: fresh_map(layout, encoding, words_1eb0),
            system,
            variables: VariableBlock {
                random_state: FRESH_RANDOM_STATE,
                map_selves: Vec::new(),
                banks: banks.into_iter().map(|n| vec![0; n]).collect(),
                strings: Vec::new(),
                common_ints: Vec::new(),
                common_strings: Vec::new(),
                keyed: Vec::new(),
            },
            hero_block: fresh_hero_block(layout, encoding),
            pictures: Vec::new(),
            list: Vec::new(),
            cdb: Vec::new(),
            trailer: vec![CONTAINER_TRAILER],
        })
    }

    /// Reads `state` as a stream of `layout`: the whole of it, to the closing
    /// zero byte. The stream is taken as written by the build of the layout's
    /// own version magic ([`StateLayout::version_magic`]).
    pub fn parse(state: &[u8], layout: StateLayout) -> Result<Self, StateError> {
        Self::parse_build(state, layout, false)
    }

    /// [`Self::parse`] of a stream whose header record holds `magic`: the fields of the layout
    /// the build of that magic does not write are not read (v3.05 to v3.651, `0x8A..=0x9C`).
    pub fn parse_magic(state: &[u8], layout: StateLayout, magic: u16) -> Result<Self, StateError> {
        let mut reader = StateReader::for_build(state, layout, magic, false);
        let head = reader.head()?;
        reader.finish(head)
    }

    /// The same stream, as the build whose header record holds `magic` writes it: the fields
    /// that build does not write are dropped, and the runs it writes shorter are cut at their
    /// end. Meant for a fresh stream ([`Self::fresh`]), written under the layout's own magic,
    /// stamped with an older build's: which words of a shorter run the older build leaves out is
    /// not confirmed, so the run keeps its first bytes. A magic of another layout, the `0x7D`
    /// layout, or a stream that does not read back under `magic` only changes the stamp.
    #[must_use]
    pub fn with_version_magic(self, magic: u16) -> Self {
        self.with_version_magic_on(magic, DEFAULT_SCREEN.0)
    }

    /// [`Self::with_version_magic`] for a game whose screen is `screen_width` wide, which
    /// picks the word a v2.20 system record gains: a `0x7F` record ends in one more word than a
    /// `0x7D` one and a `0x80` record in two, and a word it already holds is kept.
    #[must_use]
    pub fn with_version_magic_on(mut self, magic: u16, screen_width: i32) -> Self {
        let gates = |magic| Gates {
            layout: self.layout,
            magic,
        };
        let (from_keys, to_keys) = (
            gates(self.version_magic).string_keys(),
            gates(magic).string_keys(),
        );
        self.version_magic = magic;
        self.fit_v200_record(screen_width);
        if self.layout == StateLayout::Version200
            || StateLayout::from_magic(magic) != Some(self.layout)
        {
            return self;
        }
        if from_keys != to_keys {
            for character in self.characters_mut() {
                if let Some(bytes) = rekey_strings(&character.strings_08.bytes, from_keys, to_keys)
                {
                    character.strings_08.bytes = bytes;
                }
            }
        }
        Self::parse_magic(&self.write(), self.layout, magic).unwrap_or(self)
    }

    /// Gives the `0x7D`-layout system record the length its version magic writes. Under `0x7F`
    /// it ends in one more word than a `0x7D` one, and under `0x80` in two: the same word, then
    /// a zero one. The first starts as 5 on a screen narrower than 640 and as 10 otherwise.
    /// Words the record already holds are kept. Game.exe reads them by the magic alone, so a
    /// record that lacks one is refused as corrupted.
    pub(crate) fn fit_v200_record(&mut self, screen_width: i32) {
        if self.layout != StateLayout::Version200 {
            return;
        }
        let wanted = match self.version_magic {
            V220_MAGIC => V220_SYSTEM_WORD,
            V200_LATE_MAGIC => V200_LATE_SYSTEM_TAIL.len(),
            _ => 0,
        };
        for part in &mut self.system.parts {
            let SystemPart::Raw(raw) = part else {
                continue;
            };
            let mut reader = StateReader::new(&raw.bytes, StateLayout::Version200);
            if reader.v200_system_scan().is_err() {
                continue;
            }
            let extra = reader.rest.len();
            if extra == wanted {
                continue;
            }
            let held = reader.rest.first_chunk::<4>().copied();
            raw.bytes.truncate(raw.bytes.len().saturating_sub(extra));
            if wanted > 0 {
                let word: i32 = if screen_width < 640 { 5 } else { 10 };
                raw.bytes.extend(held.unwrap_or_else(|| word.to_le_bytes()));
                let zeros = wanted.saturating_sub(V220_SYSTEM_WORD);
                raw.bytes.resize(raw.bytes.len().saturating_add(zeros), 0);
            }
        }
    }

    /// The map events, the hero and the followers.
    pub(crate) fn characters_mut(&mut self) -> impl Iterator<Item = &mut Character> {
        self.map
            .events
            .iter_mut()
            .map(|event| &mut event.character)
            .chain(std::iter::once(&mut self.hero_block.hero))
            .chain(self.hero_block.followers.iter_mut())
    }

    /// [`Self::parse`] of a stream whose header magic is `0x80` when `v200_late`
    /// (its system record can carry [`V200_LATE_SYSTEM_TAIL`]).
    pub(crate) fn parse_build(
        state: &[u8],
        layout: StateLayout,
        v200_late: bool,
    ) -> Result<Self, StateError> {
        let magic = layout.version_magic();
        let mut reader = StateReader::for_build(state, layout, magic, v200_late);
        let head = reader.head()?;
        reader.finish(head)
    }

    /// The stream as bytes: the bytes [`Self::parse`] read, when nothing was
    /// changed.
    pub fn write(&self) -> Vec<u8> {
        let mut w = StreamWriter::new(false).with_gates(Gates {
            layout: self.layout,
            magic: self.version_magic,
        });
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
        if w.holds(Gates::header_maps) {
            self.header_maps.write(w);
        }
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
        if w.holds(Gates::record_list) {
            w.count(self.list.len());
            for entry in &self.list {
                w.text32(&entry.name);
                w.words(&entry.words);
            }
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
    /// The names of the fields in which `other` differs from this stream, for a report: a section's
    /// field, or a character's run named by its names. Never the bytes themselves, which may be
    /// game text.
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
        field("variables: random state", x.random_state == y.random_state);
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

/// The tables of a fresh stream of `layout`: its system block template, the sizes of its ten
/// variable banks, and the words of its run.
fn fresh_tables(layout: StateLayout) -> (&'static [u8], Vec<usize>, [i32; 11]) {
    match layout {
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
    }
}

/// A character's string table (`i16 n`, then per entry a 4-byte key when `from_keys`, and
/// a `u16`-sized string) written for a build with keys (`to_keys`) or without: a key
/// dropped is lost, a key added is 0 (the key a fresh character's one entry has). `None`
/// when `bytes` does not read as such a table.
fn rekey_strings(bytes: &[u8], from_keys: bool, to_keys: bool) -> Option<Vec<u8>> {
    let count = i16::from_le_bytes(*bytes.first_chunk()?);
    let mut rest = bytes.get(2..)?;
    let mut out = count.to_le_bytes().to_vec();
    for _ in 0..count.max(0) {
        if from_keys {
            rest = rest.get(4..)?;
        }
        let len = usize::from(u16::from_le_bytes(*rest.first_chunk()?));
        let entry = rest.get(..2 + len)?;
        rest = rest.get(2 + len..)?;
        if to_keys {
            out.extend([0; 4]);
        }
        out.extend(entry);
    }
    rest.is_empty().then_some(out)
}

/// A raw run of a fresh stream: `bytes`, not text.
fn fresh_raw(name: &'static str, bytes: Vec<u8>) -> Raw {
    Raw {
        name,
        bytes,
        text: false,
    }
}

/// The sentinel map of a fresh stream (id `-1`, which no game map shares, so the first patch
/// rebuilds the map), with the run `words_1eb0`.
fn fresh_map(layout: StateLayout, encoding: WolfEncoding, words_1eb0: [i32; 11]) -> MapRecord {
    let v200 = layout == StateLayout::Version200;
    let empty = || RawText::from_text("", encoding);
    MapRecord {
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
            words_1eb0.iter().flat_map(|w| w.to_le_bytes()).collect(),
        ),
        raw_1e98: fresh_raw(
            if v200 {
                V200_VECTOR_RUN
            } else {
                "+0x1e98 vector"
            },
            vec![0; 4],
        ),
    }
}

/// The hero and the five followers of a fresh stream, at rest.
fn fresh_hero_block(layout: StateLayout, encoding: WolfEncoding) -> HeroBlock {
    let v200 = layout == StateLayout::Version200;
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
    HeroBlock {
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
    }
}

#[cfg(test)]
mod tests;
