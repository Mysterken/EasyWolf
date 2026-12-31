//! Variable tables and the numeric variable references used in command
//! arguments.
//!
//! Reference ranges, matched against the Sample Game's system database names
//! and the comments next to the commands that use them:
//!
//! | Range | Meaning |
//! |---|---|
//! | below `1_000_000` (and all negatives) | the literal value |
//! | `1_000_000 + 10 * e + n`, `e` in `0..10_000` | self variable `n` of map event `e` on the current map |
//! | `1_100_000 + n`, `n` in `0..10` | self variable `n` of the running map event |
//! | `1_600_000 + n`, `n` in `0..100` | common self variable `C[n]` of the running common event (`5..10` hold strings) |
//! | `2_000_000 + n` | normal variable `V[n]` (`SysDataBase` type 14, row 0 "Cook Appears" is `2000000`) |
//! | `3_000_000 + n` | string variable `S[n]` (type 4) |
//! | `9_000_000 + n` | system variable `n` (type 6, row 2 "Message Window Y" is `9000002`) |
//! | `1_000_000_000 + r`, `1_100_000_000 + r`, `1_300_000_000 + r`, `r` below `100_000_000` | a cell of the user, variable or system database: type `r / 1_000_000`, data `r % 1_000_000 / 100`, field `r % 100` ([`DbRef`]; `Scope` resolves them against the databases) |
//! | `9_100_000 + 10 * e + f`, `e` in `0..8_000` | field `f` of map event `e` (read from [`VariableStore::event_fields`]; writes queue an [`EventCharWrite`]) |
//! | `9_180_000 + 10 * c + f` | field `f` of character `c` (0 the hero, 1..=5 the followers), see [`HeroFields`] |
//! | `9_190_000 + f` | field `f` of the running map event, read from [`VariableStore::event_fields`] (writes queue an [`EventCharWrite`]) |
//! | `15_000_000 + 100 * y + n`, `n` in `0..100` | common self variable `C[n]` of common event `y` (`5..10` hold strings) |
//! | `8_000_000 + x`, `x` in `0..1_000_000` | a random number in `0..=x` per read; read-only |
//! | `9_900_000 + n` | system string `n` (`Editor.Lang.SystemString.txt`; CE 188 copies `9900033` "`RO` Playing BGM File"; `40..49` the option texts of the last choice window) |
//!
//! Common self variables belong to their common event ([`CommonSelves`]),
//! shared by its calls and its parallel run; the [`VariableStore`] alone
//! reads them as 0, as it does database cells. Other
//! ranges (spare variables, event info) are not supported: they read as 0 and cannot be written.

use crate::camera_axes::{AxesSlot, CameraTags, NO_AXES};
use rustc_hash::FxHashMap;
use std::cell::Cell;

use crate::var_table::VarTable;
use std::rc::Rc;

use crate::actor::RouteTarget;
use crate::character_shadow::{CharacterShadows, low_byte, low_word};
use crate::clock_tape::SharedClockTape;
use crate::database::DbKind;
use crate::direction::Direction;
use crate::follower::FOLLOWER_COUNT;
use crate::input::dik_name;
use crate::parallel::NO_MAP_EVENT;
use crate::play_time::{SYSTEM_ELAPSED_FRAMES, SYSTEM_INNER_FPS};
use crate::random::{RandomSource, SharedRandom};
use crate::screen::{CameraSpace, CameraWrite};

use crate::fog::{
    DEFAULT_FOG_BLEND, DEFAULT_FOG_NUMBER, DEFAULT_FOG_OPACITY, SYSTEM_FOG_BLEND,
    SYSTEM_FOG_NUMBER, SYSTEM_FOG_OPACITY,
};
use crate::system_info::{
    DEFAULT_CHOICE_SE, DEFAULT_FOLLOWER_SPACING, DEFAULT_KEY_CONFIG_KEYBOARD,
    DEFAULT_KEY_CONFIG_PAD, DEFAULT_KEY_REPEAT_FIRST, DEFAULT_KEY_REPEAT_NEXT,
    DEFAULT_MESSAGE_SPEED, DEFAULT_MESSAGE_WAIT, DEFAULT_PICTURE_TEXT_SPEED, FONT_SYSTEM_STRINGS,
    NO_CHOICE_CURSOR, SYSTEM_CHOICE_CANCEL_SE, SYSTEM_CHOICE_CONFIRM_SE, SYSTEM_CHOICE_CURSOR,
    SYSTEM_CHOICE_CURSOR_SE, SYSTEM_FOLLOWER_SPACING, SYSTEM_FONT_THICKNESS, SYSTEM_HERO_SHADOW,
    SYSTEM_KEY_CONFIG_KEYBOARD, SYSTEM_KEY_CONFIG_KEYBOARD_CODES, SYSTEM_KEY_CONFIG_PAD,
    SYSTEM_KEY_CONFIG_PAD_CODES, SYSTEM_KEY_REPEAT_FIRST, SYSTEM_KEY_REPEAT_NEXT,
    SYSTEM_MAP_ZOOM_SMOOTH, SYSTEM_MASTER_VOLUMES, SYSTEM_MESSAGE_SPEED, SYSTEM_MESSAGE_WAIT,
    SYSTEM_MESSAGE_WINDOW_X, SYSTEM_MOUSE_WHEEL, SYSTEM_NEXT_PICTURE_NEAREST,
    SYSTEM_PANORAMA_NUMBER, SYSTEM_PICTURE_TEXT_SPEED, SYSTEM_STRING_TITLE_BAR,
    SYSTEM_TOUCH_TO_MOUSE, SYSTEM_WINDOW_SCALING, is_read_only_system,
};

/// Self variables per map event.
pub const SELF_VARIABLE_COUNT: usize = 10;
/// Common self variables per common event.
pub const COMMON_SELF_COUNT: usize = 100;
/// Common self variables `5..10` hold strings (Sample Game "Change Items"
/// keeps the item name in `C[8]`; string arguments arrive in `C[5..]`).
pub const COMMON_SELF_STRINGS: std::ops::Range<usize> = 5..10;

/// System variable 95, "Playing BGM Volume (%)": written when music starts
/// ([`crate::audio::bgm_volume_percent`]).
pub const SYSTEM_BGM_VOLUME: u32 = 95;
/// System variable 96, "Playing BGM Tempo/Pitch (%)": 100 at the start, written when music starts
/// ([`crate::audio::bgm_pitch_percent`]).
pub const SYSTEM_BGM_PITCH: u32 = 96;
/// System variables 104 and 105, "Camera X / Y" in pixels: the
/// camera's top-left corner on the map. A write moves the camera
/// ([`VariableStore::take_camera_writes`]).
pub const SYSTEM_CAMERA_X: u32 = 104;
/// System variable 108: the commands run so far this frame, heavy ones
/// weighted ([`VariableStore::frame_commands`]).
pub const SYSTEM_FRAME_COMMANDS: u32 = 108;
/// System variable 105: the camera's Y in pixels (see [`SYSTEM_CAMERA_X`]).
pub const SYSTEM_CAMERA_Y: u32 = 105;
/// System variable 110: the random generator's seed. A write re-seeds
/// the generator that events, routes and `8_000_000 + x` references all
/// draw from, a read gives its current state.
pub const SYSTEM_RANDOM_SEED: u32 = 110;
/// System variable 120, "Reset history": what last sent the game back to
/// its title, [`RESET_BY_F12`] or [`RESET_BY_TITLE_COMMAND`]; 0 before any.
/// The host writes it as it resets the game, so the title's events can tell
/// how they were reached.
pub const SYSTEM_RESET_HISTORY: u32 = 120;
/// [`SYSTEM_RESET_HISTORY`] after the player's F12 reset.
pub const RESET_BY_F12: i32 = 1;
/// [`SYSTEM_RESET_HISTORY`] after the "return to title" event command.
pub const RESET_BY_TITLE_COMMAND: i32 = 2;
/// What [`SYSTEM_BGM_VOLUME`] and [`SYSTEM_BGM_PITCH`] read before any
/// music sets them.
const FULL_PERCENT: i32 = 100;

/// System string 73: the current basic data folder's name.
const SYSTEM_STRING_BASIC_FOLDER: u32 = 73;
/// System string 76: the operating system's language name.
const SYSTEM_STRING_OS_LANGUAGE: u32 = 76;

const LITERAL_LIMIT: i32 = 1_000_000;
/// Self variables of any map event: `1_000_000 + 10 * event + slot`.
/// The relative range below translates into it.
const MAP_EVENT_SELF_BASE: i32 = 1_000_000;
const MAP_EVENT_SELF_SPAN: i32 = 100_000;
const SELF_BASE: i32 = 1_100_000;
const COMMON_SELF_BASE: i32 = 1_600_000;
const NORMAL_BASE: i32 = 2_000_000;
const STRING_BASE: i32 = 3_000_000;
/// Random variables: `8_000_000 + x` reads a value in `0..=x`.
const RANDOM_BASE: i32 = 8_000_000;
const SYSTEM_BASE: i32 = 9_000_000;
const SYSTEM_STRING_BASE: i32 = 9_900_000;
/// Character variables: map events, then the hero and followers, then the
/// running event, all with 10 fields each.
const CHARACTER_BASE: i32 = 9_100_000;
const CHARACTER_SPAN: i32 = 100_000;
/// Offsets in the character range where the hero and followers begin and
/// where the running event's fields begin.
const HERO_OFFSET: u32 = 80_000;
const THIS_EVENT_OFFSET: u32 = 90_000;
/// Common self variables of any common event: `15_000_000 + 100 * event + slot`.
const OTHER_COMMON_SELF_BASE: i32 = 15_000_000;
const OTHER_COMMON_SELF_SPAN: i32 = 1_000_000;
/// Fields per character in the character range.
const CHARACTER_FIELDS: u32 = 10;
/// Width of the string and system ranges.
const RANGE_SPAN: i32 = 100_000;
/// Width of the random range, `8_000_000 ..= 8_999_999`.
const RANDOM_SPAN: i32 = 1_000_000;
/// Width of the normal-variable range: the normal variables plus spare
/// variables 1..9, which Game.exe reads as plain integers.
const NORMAL_SPAN: i32 = 1_000_000;
/// Database references: the base of each range, the span of each (100
/// types of 1,000,000 ids), and the strides inside it.
const USER_DB_BASE: i32 = 1_000_000_000;
const VARIABLE_DB_BASE: i32 = 1_100_000_000;
const SYSTEM_DB_BASE: i32 = 1_300_000_000;
const DB_SPAN: i32 = 100_000_000;
const DB_TYPE_STRIDE: u32 = 1_000_000;
const DB_DATA_STRIDE: u32 = 100;

/// A decoded variable reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VarRef {
    /// A literal value, not a reference.
    Literal(i32),
    /// Self variable `0..10` of the running map event.
    SelfVar(usize),
    /// Self variable `slot` (`0..10`) of map event `event_id` on the
    /// current map.
    MapEventSelf {
        /// The map event's ID.
        event_id: u32,
        /// The self variable slot, `0..10`.
        slot: usize,
    },
    /// Common self variable `0..100` of the running common event.
    CommonSelf(usize),
    /// Common self variable `slot` (`0..100`) of common event
    /// `common_event`, whichever event is running (`5..10` hold strings).
    OtherCommonSelf {
        /// The common event's ID.
        common_event: u32,
        /// The common self variable slot, `0..100`.
        slot: usize,
    },
    /// A normal variable by number.
    Normal(u32),
    /// A string variable by number.
    String(u32),
    /// A system variable by number.
    System(u32),
    /// System string `n`.
    SystemString(u32),
    /// Field `field` (`0..10`) of character `character` (`0..10`; 0 the
    /// hero, 1..=5 the followers): Game.exe.
    Character {
        /// The character, `0..10` (0 the hero, 1 to 5 the followers).
        character: usize,
        /// The field, `0..10`.
        field: usize,
    },
    /// Field `field` (`0..10`) of map event `event_id`.
    MapEventCharacter {
        /// The map event's ID.
        event_id: u32,
        /// The field, `0..10`.
        field: usize,
    },
    /// Field `field` (`0..10`) of the running map event.
    ThisEventCharacter {
        /// The field, `0..10`.
        field: usize,
    },
    /// A cell of the user database (`1_000_000_000 ..= 1_099_999_999`).
    Udb(DbRef),
    /// A cell of the variable database (`1_100_000_000 ..= 1_199_999_999`).
    Cdb(DbRef),
    /// A cell of the system database (`1_300_000_000 ..= 1_399_999_999`).
    Sdb(DbRef),
    /// `8_000_000 + max`: each read rolls a number in `0..=max` (the manual's
    /// "8000000+X"); it cannot be written.
    Random(u32),
    /// A reference outside the supported ranges.
    Unsupported(i32),
}

/// A database cell a reference names: `r` above the range's base is
/// `type * 1_000_000 + data * 100 + field`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DbRef {
    /// The database type's index.
    pub type_index: u32,
    /// The data (row) index.
    pub data_index: u32,
    /// The field index.
    pub field_index: u32,
}

impl DbRef {
    fn decode(offset: u32) -> Self {
        Self {
            type_index: offset / DB_TYPE_STRIDE,
            data_index: offset % DB_TYPE_STRIDE / DB_DATA_STRIDE,
            field_index: offset % DB_DATA_STRIDE,
        }
    }
}

impl VarRef {
    /// Whether this is a common self slot that holds a string
    /// ([`COMMON_SELF_STRINGS`]).
    pub fn is_string_slot(&self) -> bool {
        match *self {
            Self::CommonSelf(slot) | Self::OtherCommonSelf { slot, .. } => {
                COMMON_SELF_STRINGS.contains(&slot)
            }
            _ => false,
        }
    }

    /// The database and cell of a database reference.
    pub fn database(self) -> Option<(DbKind, DbRef)> {
        match self {
            Self::Udb(cell) => Some((DbKind::User, cell)),
            Self::Cdb(cell) => Some((DbKind::Variable, cell)),
            Self::Sdb(cell) => Some((DbKind::System, cell)),
            _ => None,
        }
    }
}

/// `n` as an index; `usize::MAX` (never in range) where `usize` is narrower
/// than 32 bits.
fn index(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// `n` split into the block of `per_block` slots it falls in and the slot
/// within it (`(0, 0)` for an empty block size, which no caller passes).
fn split(n: u32, per_block: u32) -> (u32, usize) {
    (
        n.checked_div(per_block).unwrap_or(0),
        index(n.checked_rem(per_block).unwrap_or(0)),
    )
}

impl VarRef {
    /// Decodes the raw reference `raw` (a command argument) into the variable it names.
    pub fn decode(raw: i32) -> Self {
        let offset = |base: i32, span: i32| {
            raw.checked_sub(base)
                .filter(|n| (0..span).contains(n))
                .and_then(|n| u32::try_from(n).ok())
        };
        if raw < LITERAL_LIMIT {
            return Self::Literal(raw);
        }
        if let Some(n) = offset(MAP_EVENT_SELF_BASE, MAP_EVENT_SELF_SPAN) {
            let per_event = u32::try_from(SELF_VARIABLE_COUNT).unwrap_or(u32::MAX);
            let (event_id, slot) = split(n, per_event);
            return Self::MapEventSelf { event_id, slot };
        }
        let self_span = i32::try_from(SELF_VARIABLE_COUNT).unwrap_or(i32::MAX);
        if let Some(n) = offset(SELF_BASE, self_span) {
            return Self::SelfVar(index(n));
        }
        let common_span = i32::try_from(COMMON_SELF_COUNT).unwrap_or(i32::MAX);
        if let Some(n) = offset(COMMON_SELF_BASE, common_span) {
            return Self::CommonSelf(index(n));
        }
        if let Some(n) = offset(NORMAL_BASE, NORMAL_SPAN) {
            return Self::Normal(n);
        }
        if let Some(n) = offset(STRING_BASE, RANGE_SPAN) {
            return Self::String(n);
        }
        if let Some(n) = offset(RANDOM_BASE, RANDOM_SPAN) {
            return Self::Random(n);
        }
        if let Some(n) = offset(SYSTEM_BASE, RANGE_SPAN) {
            return Self::System(n);
        }
        if let Some(n) = offset(SYSTEM_STRING_BASE, RANGE_SPAN) {
            return Self::SystemString(n);
        }
        if let Some(n) = offset(USER_DB_BASE, DB_SPAN) {
            return Self::Udb(DbRef::decode(n));
        }
        if let Some(n) = offset(VARIABLE_DB_BASE, DB_SPAN) {
            return Self::Cdb(DbRef::decode(n));
        }
        if let Some(n) = offset(SYSTEM_DB_BASE, DB_SPAN) {
            return Self::Sdb(DbRef::decode(n));
        }
        if let Some(n) = offset(CHARACTER_BASE, CHARACTER_SPAN) {
            let fields = CHARACTER_FIELDS;
            return if n >= THIS_EVENT_OFFSET {
                Self::ThisEventCharacter {
                    field: split(n, fields).1,
                }
            } else if n >= HERO_OFFSET {
                let (character, field) = split(n.saturating_sub(HERO_OFFSET), fields);
                Self::Character {
                    character: index(character),
                    field,
                }
            } else {
                let (event_id, field) = split(n, fields);
                Self::MapEventCharacter { event_id, field }
            };
        }
        if let Some(n) = offset(OTHER_COMMON_SELF_BASE, OTHER_COMMON_SELF_SPAN) {
            let per_event = u32::try_from(COMMON_SELF_COUNT).unwrap_or(u32::MAX);
            let (common_event, slot) = split(n, per_event);
            return Self::OtherCommonSelf { common_event, slot };
        }
        Self::Unsupported(raw)
    }
}

/// The map event a reference is resolved for: self variables are its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventScope {
    /// The ID of the map the event is on.
    pub map_id: u32,
    /// The map event's ID.
    pub event_id: u32,
}

/// The hero's fields as the character variables read them, kept up to
/// date by the [`crate::EventRunner`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeroFields {
    /// Field 0 and 1: the tile holding the position.
    pub tile: (i32, i32),
    /// Field 2 and 3: the position in half tiles.
    pub position: (i32, i32),
    /// Field 4: the height off the ground.
    pub height: i32,
    /// The hero's drawn position in half tiles: where it stands now, which
    /// differs from [`Self::position`] (the target) while it slides there.
    pub drawn_position: (i32, i32),
    /// Field 6: the facing, numpad 1..=9.
    pub facing: i32,
    /// Field 7 and 8: the sub-tile pixel offset.
    pub pixel: (i32, i32),
    /// Field 5: the shadow number (`0..=255`, raw: 255, no shadow, stays 255).
    /// A map event's is its actor's (0 without an active page); the hero's mirrors
    /// [`VariableStore::shadows`].
    pub shadow: i32,
}

/// A character variable write for the hero, applied by the
/// [`crate::EventRunner`] to the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroWrite {
    /// Sets the hero's facing.
    Facing(Direction),
    /// Sets the pixel offset right of the hero's position.
    PixelX(i32),
    /// Sets the pixel offset below the hero's position.
    PixelY(i32),
    /// Sets the target position's half-tile column; the hero slides there.
    HalfX(i32),
    /// Sets the target position's half-tile row; the hero slides there.
    HalfY(i32),
    /// Sets the hero's height off the ground.
    Height(i32),
}

/// A character variable write for a map event, applied by the
/// [`crate::EventRunner`] to its actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventFieldWrite {
    /// Sets the target position's half-tile column; the event slides there.
    HalfX(i32),
    /// Sets the target position's half-tile row; the event slides there.
    HalfY(i32),
    /// Sets the event's height off the ground.
    Height(i32),
    /// Sets the shadow graphic byte.
    Shadow(u8),
    /// Sets the event's facing.
    Facing(Direction),
    /// Sets the pixel offset right of the event's position.
    PixelX(i32),
    /// Sets the pixel offset below the event's position.
    PixelY(i32),
}

/// A write to a map event's character variable, queued for the runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventCharWrite {
    /// The map event's ID.
    pub event_id: u32,
    /// What was written.
    pub write: EventFieldWrite,
}

impl HeroFields {
    /// Shows `write`, made through field `field` with `value`, in these
    /// fields (a tile field keeps the value written, not its half-tile
    /// quotient).
    fn apply_write(&mut self, write: EventFieldWrite, field: usize, value: i32) {
        match write {
            EventFieldWrite::HalfX(x) => {
                self.position.0 = x;
                self.tile.0 = if field == 0 { value } else { x.div_euclid(2) };
            }
            EventFieldWrite::HalfY(y) => {
                self.position.1 = y;
                self.tile.1 = if field == 1 { value } else { y.div_euclid(2) };
            }
            EventFieldWrite::Height(height) => self.height = height,
            EventFieldWrite::Shadow(shadow) => self.shadow = i32::from(shadow),
            #[allow(
                clippy::as_conversions,
                reason = "`Direction` is `repr(u8)` with the numpad values as discriminants"
            )]
            EventFieldWrite::Facing(facing) => self.facing = i32::from(facing as u8),
            EventFieldWrite::PixelX(x) => self.pixel.0 = x,
            EventFieldWrite::PixelY(y) => self.pixel.1 = y,
        }
    }
}

/// The character variable field holding a character's shadow.
const SHADOW_FIELD: usize = 5;

/// The follower slot of character `character`: characters 1..=5 are slots 0..=4.
fn follower_slot(character: usize) -> Option<usize> {
    character
        .checked_sub(1)
        .filter(|&slot| slot < FOLLOWER_COUNT)
}

/// System variable 35, "Hero Moving? (1=YES)": 1 while the hero's drawn
/// position differs from its target position.
pub const SYSTEM_HERO_MOVING: u32 = 35;

/// System string 25: `[RO] メッセージ文` (message text), the text of the
/// latest message (command 101) that the game's own message window reads.
pub const SYSTEM_STRING_MESSAGE_TEXT: u32 = 25;

/// System string 26: `メッセージ接頭辞` (message prefix), read/write: put
/// before the text of every message (command 101) once its face line is
/// dropped, before the text codes are compiled.
pub const SYSTEM_STRING_MESSAGE_PREFIX: u32 = 26;

/// System string 27: `メッセージ接尾辞` (message suffix), read/write: put
/// after the text of every message, as [`SYSTEM_STRING_MESSAGE_PREFIX`] is
/// put before it.
pub const SYSTEM_STRING_MESSAGE_SUFFIX: u32 = 27;

/// Default keyboard key name of system string `n` (`1..=3`: Confirm,
/// Cancel, Sub) while no binding was stored; `""` for every other string.
fn default_system_string(n: u32) -> &'static str {
    match n {
        1 => "SPACE",
        2 => "ESC",
        3 => "S",
        _ => "",
    }
}

/// The names of pad buttons 1..=20 (codes 301..=320), for system strings 4..=6 on a Japanese
/// system.
const PAD_NAMES_JAPANESE: [&str; 20] = [
    "ボタン1",
    "ボタン2",
    "ボタン3",
    "ボタン4",
    "ボタン5",
    "ボタン6",
    "ボタン7",
    "ボタン8",
    "ボタン9",
    "ボタン10",
    "ボタン11",
    "ボタン12",
    "ボタン13",
    "ボタン14",
    "ボタン15",
    "ボタン16",
    "ボタン17",
    "ボタン18",
    "ボタン19",
    "ボタン20",
];

/// [`PAD_NAMES_JAPANESE`] on a system of any other language.
const PAD_NAMES_ENGLISH: [&str; 20] = [
    "Button 1",
    "Button 2",
    "Button 3",
    "Button 4",
    "Button 5",
    "Button 6",
    "Button 7",
    "Button 8",
    "Button 9",
    "Button 10",
    "Button 11",
    "Button 12",
    "Button 13",
    "Button 14",
    "Button 15",
    "Button 16",
    "Button 17",
    "Button 18",
    "Button 19",
    "Button 20",
];

/// The language of the host's system, which names the pad buttons of system strings 4..=6. A
/// fact of the machine, not of the game: saves never carry it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SystemLanguage {
    /// Japanese, also when the system's language is not known.
    #[default]
    Japanese,
    /// Any other language; the names read in English.
    English,
}

impl SystemLanguage {
    /// The language of a locale name (`ja-JP`, `en_US.UTF-8`) or of [`Self::name`]. An empty
    /// name and the language-neutral `C` and `POSIX` locales are not known.
    pub fn from_locale_name(name: &str) -> Self {
        let language = name.split(['-', '_', '.', '@']).next().unwrap_or_default();
        let known_japanese =
            language.eq_ignore_ascii_case("ja") || language.eq_ignore_ascii_case("japanese");
        let unknown = language.is_empty()
            || language.eq_ignore_ascii_case("c")
            || language.eq_ignore_ascii_case("posix");
        if known_japanese || unknown {
            Self::Japanese
        } else {
            Self::English
        }
    }

    /// The name a bug bundle records, which [`Self::from_locale_name`] reads back.
    pub fn name(self) -> &'static str {
        match self {
            Self::Japanese => "Japanese",
            Self::English => "English",
        }
    }
}

/// The group of key config slots (52..=54 keyboard, 55..=57 pad) system
/// variable `n` belongs to: the slots, their valid codes and their defaults.
fn key_config_group(
    n: u32,
) -> Option<(
    std::ops::RangeInclusive<u32>,
    std::ops::RangeInclusive<i32>,
    [i32; 3],
)> {
    if SYSTEM_KEY_CONFIG_KEYBOARD.contains(&n) {
        Some((
            SYSTEM_KEY_CONFIG_KEYBOARD,
            SYSTEM_KEY_CONFIG_KEYBOARD_CODES,
            DEFAULT_KEY_CONFIG_KEYBOARD,
        ))
    } else if SYSTEM_KEY_CONFIG_PAD.contains(&n) {
        Some((
            SYSTEM_KEY_CONFIG_PAD,
            SYSTEM_KEY_CONFIG_PAD_CODES,
            DEFAULT_KEY_CONFIG_PAD,
        ))
    } else {
        None
    }
}

/// The screen of a game whose screen size was never set ([`VariableStore::screen_size`]).
pub const DEFAULT_SCREEN: (i32, i32) = (320, 240);

/// What a write of -1 to system variables 1..=4 (the message and choice windows'
/// positions) resolves to, in variable order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowPositionDefaults([i32; 4]);

impl Default for WindowPositionDefaults {
    /// Those of a screen-relative game on [`DEFAULT_SCREEN`].
    fn default() -> Self {
        Self([8, 152, 160, 48])
    }
}

impl WindowPositionDefaults {
    /// What system variable `n` holds after a write of `value`: its default
    /// coordinate for -1 in 1..=4, else `value`.
    fn resolve(self, n: u32, value: i32) -> i32 {
        n.checked_sub(SYSTEM_MESSAGE_WINDOW_X)
            .filter(|_| value == -1)
            .and_then(|index| self.0.get(usize::try_from(index).ok()?).copied())
            .unwrap_or(value)
    }
}

/// Every variable table. Unset entries read as 0 (numbers) or `""`
/// (strings), but for two system variables ([`VariableStore::system_var`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariableStore {
    /// Normal variables `V[n]`.
    pub globals: VarTable<i32>,
    /// String variables `S[n]`.
    pub strings: VarTable<String>,
    /// System variables.
    pub system: VarTable<i32>,
    /// System strings, set by the host; events read them and write only the
    /// title bar override (60) and the message prefix and suffix (26, 27)
    /// ([`Self::set_string`]).
    pub system_strings: VarTable<String>,
    /// The host's language ([`SystemLanguage`]), which the host sets.
    pub system_language: SystemLanguage,
    /// The name of the folder the basic data came from (system string 73), which the host sets.
    pub basic_folder: String,
    /// Self variables, keyed by `(map_id, event_id)`.
    pub self_vars: FxHashMap<(u32, u32), [i32; SELF_VARIABLE_COUNT]>,
    /// The hero as the character variables read it; not saved, the runner
    /// refreshes it every tick.
    pub hero: HeroFields,
    /// The hero's and the followers' shadows (field 5 of characters 0..=5). A write
    /// takes effect at once for the variables' own reads; a savestate keeps them in a
    /// section of their own.
    pub shadows: CharacterShadows,
    /// The shadows as drawn and as command 124's field 8 reads them: [`Self::shadows`]
    /// as of the last [`Self::latch_shadows`], which the runner calls once a tick, plus
    /// the character variable writes made since. Not saved: a restore latches the
    /// restored shadows.
    pub drawn_shadows: CharacterShadows,
    /// The map events as the character variables read them (`9_100_000 + 10 * e + f`
    /// and `9_190_000 + f`), keyed by event ID; not saved, the runner refreshes
    /// them every tick. An event not in the map reads 0.
    pub event_fields: VarTable<HeroFields>,
    /// The sheet each map event is drawn with (character field 9), by event id:
    /// `""` without an active page or for a page drawn as a map chip.
    pub(crate) event_sprites: VarTable<String>,
    /// Writes to the hero's character variables, oldest first, taken by the
    /// runner.
    hero_writes: Vec<HeroWrite>,
    /// Writes to the map events' character variables, oldest first, taken by
    /// the runner.
    event_writes: Vec<EventCharWrite>,
    /// Whether the game's character sheets have diagonal poses, set by the
    /// runner: without them a map event cannot face a diagonal.
    pub diagonal_sprites: bool,
    /// Graphic file names events wrote to a character's field 9 (`9100009 + 10 * e`,
    /// `9180009`, `9190009`; command 122), oldest first, taken by the runner.
    graphic_writes: Vec<(RouteTarget, String)>,
    /// The camera's top-left corner on the map in pixels, as system
    /// variables 104 / 105 read it; the runner sets it every frame.
    pub camera: (i32, i32),
    /// Game.exe's command count: every command run this frame by any interpreter counts 1, heavy
    /// file and regex string commands 50 and the save file reads and writes 10. The runner zeroes
    /// it at the start of each frame; system variable 108 reads it.
    pub frame_commands: u32,
    /// The map and screen the camera variables clamp and wrap by, set by the
    /// runner.
    pub camera_space: CameraSpace,
    /// The game's screen in pixels as the engine uses it, set by
    /// [`crate::SystemInfo::apply`] whatever system variables 116 / 117 read (0 before Ver
    /// 2.22, [`crate::compat::CompatProfile::screen_size_sysvars_enabled`]); `None` falls back
    /// to them ([`Self::screen_size`]).
    pub screen: Option<(i32, i32)>,
    /// Writes to variables 104 / 105, oldest first, taken by the runner.
    camera_writes: Vec<CameraWrite>,
    /// Which variables hold screen positions that move with the camera; not saved.
    pub(crate) camera_tags: CameraTags,
    /// The game's one generator: the random references (`8_000_000 + x`)
    /// roll it, system variable 110 reads and re-seeds it, and the events
    /// and routes of the [`crate::EventWorld`] hold handles on it
    /// ([`VariableStore::random`]).
    random: SharedRandom,
    /// The recorded readings of variables 28 to 31 a replay takes
    /// ([`VariableStore::clock_tape`]); none in an ordinary game.
    clock: SharedClockTape,
    /// The wheel notches not yet read by system variable 76; a read takes
    /// them.
    mouse_wheel: Cell<i32>,
    /// Set by [`crate::SystemInfo::apply_window_defaults`]; the host's, not saved.
    pub(crate) window_position_defaults: WindowPositionDefaults,
    /// The event commands read the system variables of a `Game.exe` before v2.20
    /// ([`crate::compat::CompatProfile::pre_v220_system_variables`]); set by
    /// [`crate::SystemInfo::apply`].
    pub(crate) pre_v220_system_variables: bool,
    /// System variable 30 is a plain stored value, not the clock's milliseconds
    /// ([`crate::compat::CompatProfile::stored_play_millis`]); set by [`crate::SystemInfo::apply`].
    pub(crate) stored_play_millis: bool,
    /// Whether events write the font system strings
    /// ([`crate::compat::CompatProfile::font_slot_strings`]).
    pub(crate) font_slot_strings: bool,
    /// The scale layout divides by ([`crate::SystemInfo::resolution_multiplier`]), which is
    /// not what system variable 119 reads in a game of up to 320 x 240 (2); set by
    /// [`crate::SystemInfo::apply`], 0 before it.
    pub(crate) layout_resolution_multiplier: i32,
}

impl VariableStore {
    /// Creates a store with every variable at its boot default.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets what a write of -1 to system variables 1..=4 resolves to, in
    /// variable order ([`crate::SystemInfo::window_position_defaults`]).
    pub(crate) fn set_window_position_defaults(&mut self, defaults: [i32; 4]) {
        self.window_position_defaults = WindowPositionDefaults(defaults);
    }

    /// The visible screen's size in pixels: [`Self::known_screen_size`], each side that is not
    /// positive taken from [`DEFAULT_SCREEN`].
    pub fn screen_size(&self) -> (i32, i32) {
        let (width, height) = self.known_screen_size();
        (
            if width > 0 { width } else { DEFAULT_SCREEN.0 },
            if height > 0 { height } else { DEFAULT_SCREEN.1 },
        )
    }

    /// The screen's size in pixels as set: [`Self::screen`] when both sides are positive, else
    /// system variables 116 / 117 as they read (0 when never set).
    pub fn known_screen_size(&self) -> (i32, i32) {
        if let Some(size) = self.screen.filter(|&(w, h)| w > 0 && h > 0) {
            return size;
        }
        (
            self.system_var(crate::system_info::SYSTEM_SCREEN_WIDTH),
            self.system_var(crate::system_info::SYSTEM_SCREEN_HEIGHT),
        )
    }

    /// The game's generator. Clone it with [`SharedRandom::share`] to roll
    /// the same numbers the `8_000_000 + x` references and system variable
    /// 110 do.
    pub const fn random(&self) -> &SharedRandom {
        &self.random
    }

    /// For a store about to stand in for another (a load, a reset, a restart): this store
    /// draws from the `running` generator, so its state, or its tape and place, carry on.
    pub fn keep_random(&mut self, running: &SharedRandom) {
        self.random = running.share();
    }

    /// The recorded clock readings, if a replay installed any.
    pub const fn clock_tape(&self) -> &SharedClockTape {
        &self.clock
    }

    /// As [`Self::keep_random`], for the clock tape and its place.
    pub fn keep_clock_tape(&mut self, running: &SharedClockTape) {
        self.clock = running.share();
    }

    /// A value in `0..=max` for a `8_000_000 + max` reference.
    fn roll_dynamic(&self, max: u32) -> i32 {
        let max = i32::try_from(max).unwrap_or(i32::MAX);
        self.random.share().range_inclusive(0, max)
    }

    /// The integer `raw` refers to (literals are themselves). String and
    /// unsupported references read as 0.
    pub fn get_int(&self, scope: EventScope, raw: i32) -> i32 {
        match VarRef::decode(raw) {
            VarRef::Literal(value) => value,
            VarRef::SelfVar(n) => self.self_var(scope, n),
            VarRef::MapEventSelf { event_id, slot } => {
                self.self_var(EventScope { event_id, ..scope }, slot)
            }
            VarRef::Normal(n) => self.globals.get(&n).copied().unwrap_or(0),
            VarRef::System(n)
                if self.pre_v220_system_variables
                    && crate::compat::pre_v220_system_variable_reads_minus_one(n) =>
            {
                -1
            }
            VarRef::System(SYSTEM_MOUSE_WHEEL) => self.mouse_wheel.take(),
            VarRef::System(n @ SYSTEM_ELAPSED_FRAMES..=SYSTEM_INNER_FPS) => self
                .clock
                .read(n, self.random.tape_position())
                .unwrap_or_else(|| self.system_var(n)),
            VarRef::System(n) => self.system_var(n),
            VarRef::Random(max) => self.roll_dynamic(max),
            VarRef::Character { character, field } => self.character_field(character, field),
            VarRef::MapEventCharacter { event_id, field } => {
                self.event_character_field(event_id, field)
            }
            VarRef::ThisEventCharacter { field } => {
                self.event_character_field(scope.event_id, field)
            }
            VarRef::String(_)
            | VarRef::SystemString(_)
            | VarRef::CommonSelf(_)
            | VarRef::OtherCommonSelf { .. }
            | VarRef::Udb(_)
            | VarRef::Cdb(_)
            | VarRef::Sdb(_)
            | VarRef::Unsupported(_) => 0,
        }
    }

    /// Stores `value` in the integer variable `raw` refers to. Returns false
    /// (and changes nothing) for literals, strings, unsupported references
    /// and the read-only system variables ([`is_read_only_system`]), whose
    /// values the host sets ([`crate::SystemInfo::apply`]).
    pub fn set_int(&mut self, scope: EventScope, raw: i32, value: i32) -> bool {
        self.camera_tags
            .set(AxesSlot::of(raw, scope, None), NO_AXES);
        match VarRef::decode(raw) {
            VarRef::SelfVar(n) => {
                let vars = self
                    .self_vars
                    .entry((scope.map_id, scope.event_id))
                    .or_default();
                if let Some(cell) = vars.get_mut(n) {
                    *cell = value;
                }
            }
            VarRef::MapEventSelf { event_id, slot } => {
                let vars = self.self_vars.entry((scope.map_id, event_id)).or_default();
                if let Some(cell) = vars.get_mut(slot) {
                    *cell = value;
                }
            }
            VarRef::Normal(n) => {
                self.globals.insert(n, value);
            }
            VarRef::System(SYSTEM_CAMERA_X) => {
                let x = self.camera_space.clamp_x(value);
                self.camera.0 = x;
                self.camera_writes.push(CameraWrite::X(x));
            }
            VarRef::System(SYSTEM_CAMERA_Y) => {
                let y = self.camera_space.clamp_y(value);
                self.camera.1 = y;
                self.camera_writes.push(CameraWrite::Y(y));
            }
            VarRef::System(SYSTEM_MOUSE_WHEEL) => self.mouse_wheel.set(value),
            // The same field as the hero's character variable 5.
            VarRef::System(SYSTEM_HERO_SHADOW) => {
                self.set_hero_shadow(value);
            }
            VarRef::System(SYSTEM_RANDOM_SEED) => {
                // The bits of the written integer are the seed.
                self.random
                    .set_seed(u32::from_ne_bytes(value.to_ne_bytes()));
            }
            VarRef::System(n) if is_read_only_system(n) => return false,
            VarRef::System(n) => self.set_plain_system(n, value),
            VarRef::Character { character, field } => {
                return self.set_character_field(character, field, value);
            }
            VarRef::MapEventCharacter { event_id, field } => {
                return self.set_event_character_field(event_id, field, value);
            }
            VarRef::ThisEventCharacter { field } => {
                return scope.event_id != NO_MAP_EVENT
                    && self.set_event_character_field(scope.event_id, field, value);
            }
            VarRef::Literal(_)
            | VarRef::Random(_)
            | VarRef::String(_)
            | VarRef::SystemString(_)
            | VarRef::CommonSelf(_)
            | VarRef::OtherCommonSelf { .. }
            | VarRef::Udb(_)
            | VarRef::Cdb(_)
            | VarRef::Sdb(_)
            | VarRef::Unsupported(_) => return false,
        }
        true
    }

    /// Stores `value` in system variable `n`, one with no side effect beyond the limits
    /// it holds its value to. A key config variable binds its slot instead.
    fn set_plain_system(&mut self, n: u32, value: i32) {
        // the font thickness stays in 1..=10.
        let value = if n == SYSTEM_FONT_THICKNESS {
            value.clamp(1, 10)
        } else if SYSTEM_MASTER_VOLUMES.contains(&n) {
            // the master volumes stay at 0 or more.
            value.max(0)
        } else if n == SYSTEM_WINDOW_SCALING
            || n == SYSTEM_MAP_ZOOM_SMOOTH
            || n == SYSTEM_NEXT_PICTURE_NEAREST
        {
            value.clamp(0, 1)
        } else if let Some((slots, codes, defaults)) = key_config_group(n) {
            self.set_key_config(n, slots, &codes, defaults, value);
            return;
        } else if n == SYSTEM_KEY_REPEAT_FIRST || n == SYSTEM_KEY_REPEAT_NEXT {
            // the key repeat's waits stay at 1 or more (Game.exe key repeat clamp).
            value.max(1)
        } else {
            // the window positions never hold a written -1.
            self.window_position_defaults.resolve(n, value)
        };
        self.system.insert(n, value);
    }

    /// Binds key config slot `n` (one of `slots`) to `value` when it is one of
    /// the group's valid `codes`, an out-of-range write being ignored. A code
    /// another slot of the group holds is swapped: that slot takes `n`'s
    /// previous code (`defaults` are what an unset slot holds).
    fn set_key_config(
        &mut self,
        n: u32,
        slots: std::ops::RangeInclusive<u32>,
        codes: &std::ops::RangeInclusive<i32>,
        defaults: [i32; 3],
        value: i32,
    ) {
        if !codes.contains(&value) {
            return;
        }
        let current = |vars: &Self, slot: u32| {
            let index = usize::try_from(slot.saturating_sub(*slots.start())).unwrap_or(0);
            vars.system
                .get(&slot)
                .copied()
                .or_else(|| defaults.get(index).copied())
        };
        let previous = current(self, n);
        let other = slots
            .clone()
            .find(|&slot| slot != n && current(self, slot) == Some(value));
        if let (Some(other), Some(previous)) = (other, previous) {
            self.system.insert(other, previous);
        }
        self.system.insert(n, value);
    }

    /// Field `field` of character `character`. Field 5 (the shadow) reads the
    /// shadow number the hero or the follower shows. Of the other fields only the
    /// hero's are kept: a follower's read 0, as does the unused field 9.
    fn character_field(&self, character: usize, field: usize) -> i32 {
        match (character, field) {
            (0, SHADOW_FIELD) => i32::from(self.hero_shadow()),
            (0, _) => Self::fields_value(&self.hero, field),
            (_, SHADOW_FIELD) => {
                follower_slot(character).map_or(0, |slot| i32::from(self.follower_shadow(slot)))
            }
            _ => 0,
        }
    }

    /// The hero's shadow number ([`crate::NO_SHADOW`] draws none).
    pub const fn hero_shadow(&self) -> u8 {
        self.shadows.hero
    }

    /// The shadow number follower `slot` (0 is the first follower) shows, its
    /// inherited and suppressed values resolved ([`CharacterShadows::follower`]).
    pub fn follower_shadow(&self, slot: usize) -> u8 {
        self.shadows.follower(slot)
    }

    /// Copies the shadows as written ([`Self::shadows`]) to the shadows drawn and read by
    /// command 124's field 8 ([`Self::drawn_shadows`]). Game.exe does this once a frame in
    /// the hero's update, so a field 8
    /// read in the tick of a write of system variable 36 still sees the previous shadow. A
    /// character variable write shows at once.
    pub const fn latch_shadows(&mut self) {
        self.drawn_shadows = self.shadows;
    }

    /// The hero's shadow number as drawn and as command 124's field 8 reads it: the
    /// value of [`Self::hero_shadow`] at the last [`Self::latch_shadows`].
    pub const fn drawn_hero_shadow(&self) -> u8 {
        self.drawn_shadows.hero
    }

    /// Follower `slot`'s shadow number as drawn and as command 124's field 8 reads it: the
    /// value of [`Self::follower_shadow`] at the last [`Self::latch_shadows`].
    pub fn drawn_follower_shadow(&self, slot: usize) -> u8 {
        self.drawn_shadows.follower(slot)
    }

    /// Writes the hero's shadow, as system variable 36 and character variable `9180005`
    /// both do: system variable 36 keeps the low 16 bits, sign-extended, and the hero
    /// shows the low byte.
    fn set_hero_shadow(&mut self, value: i32) {
        self.system.insert(SYSTEM_HERO_SHADOW, low_word(value));
        self.show_hero_shadow(low_byte(value));
    }

    /// Makes the hero show shadow number `shadow`.
    fn show_hero_shadow(&mut self, shadow: u8) {
        self.shadows.hero = shadow;
        self.hero.shadow = i32::from(shadow);
    }

    /// Takes the hero's shadow from system variable 36, where a loaded save put it, and draws it at
    /// once (Game.exe shows it at once, not a frame later). A store that never held the variable
    /// keeps the shadow it shows.
    pub fn sync_hero_shadow_from_system(&mut self) {
        if let Some(&value) = self.system.get(&SYSTEM_HERO_SHADOW) {
            self.show_hero_shadow(low_byte(value));
        }
        self.latch_shadows();
    }

    /// Writes field 5 of character `character`: the hero's goes to system variable 36 too
    /// ([`Self::set_hero_shadow`]), a follower stores `value` itself. Unlike a write of
    /// system variable 36, it also draws the low byte of `value` at once, unresolved: a
    /// follower's -2 draws 254 until the next [`Self::latch_shadows`]
    ///. False for the other characters.
    fn set_character_shadow(&mut self, character: usize, value: i32) -> bool {
        let drawn = low_byte(value);
        if character == 0 {
            self.set_hero_shadow(value);
            self.drawn_shadows.hero = drawn;
            return true;
        }
        let Some(slot) = follower_slot(character) else {
            return false;
        };
        let (Some(stored), Some(shown)) = (
            self.shadows.followers.get_mut(slot),
            self.drawn_shadows.followers.get_mut(slot),
        ) else {
            return false;
        };
        *stored = value;
        *shown = i32::from(drawn);
        true
    }

    /// Field `field` of map event `event_id` from the mirror the runner keeps
    /// ([`Self::event_fields`]): the same fields as the hero's; 0 for an event
    /// the map does not have.
    fn event_character_field(&self, event_id: u32, field: usize) -> i32 {
        self.event_fields
            .get(&event_id)
            .map_or(0, |fields| Self::fields_value(fields, field))
    }

    /// Writes field `field` (`0..=8`) of map event `event_id`: the mirror
    /// ([`Self::event_fields`]) changes at once, so reads later in the tick see
    /// the value, and the write is queued for the runner
    /// ([`Self::take_event_writes`]). The facing clamps to `1..=9`, and 5 (and
    /// the diagonals without diagonal sheets, [`Self::diagonal_sprites`]) turn
    /// the event down. False for the other fields.
    fn set_event_character_field(&mut self, event_id: u32, field: usize, value: i32) -> bool {
        let write = match field {
            0 => EventFieldWrite::HalfX(value.saturating_mul(2)),
            1 => EventFieldWrite::HalfY(value.saturating_mul(2)),
            2 => EventFieldWrite::HalfX(value),
            3 => EventFieldWrite::HalfY(value),
            4 => EventFieldWrite::Height(value),
            5 => EventFieldWrite::Shadow(u8::try_from(value.rem_euclid(256)).unwrap_or(0)),
            6 => {
                let key = u8::try_from(value.clamp(1, 9)).unwrap_or(2);
                let key = if key == 5 || (!self.diagonal_sprites && key & 1 != 0) {
                    2
                } else {
                    key
                };
                EventFieldWrite::Facing(Direction::from_numpad(key).unwrap_or(Direction::Down))
            }
            7 => EventFieldWrite::PixelX(value),
            8 => EventFieldWrite::PixelY(value),
            _ => return false,
        };
        if let Some(fields) = self.event_fields.get_mut(&event_id) {
            fields.apply_write(write, field, value);
        }
        self.event_writes.push(EventCharWrite { event_id, write });
        true
    }

    /// The shadow bytes events wrote to map events and the runner has not applied yet, oldest
    /// first, as `(event, shadow)`.
    pub(crate) fn pending_event_shadows(&self) -> impl Iterator<Item = (u32, u8)> + '_ {
        self.event_writes.iter().filter_map(|w| match w.write {
            EventFieldWrite::Shadow(shadow) => Some((w.event_id, shadow)),
            _ => None,
        })
    }

    /// The event writes made since the last call, oldest first.
    pub fn take_event_writes(&mut self) -> Vec<EventCharWrite> {
        std::mem::take(&mut self.event_writes)
    }

    /// The character fields 0..=8 of `fields` (9 reads 0).
    fn fields_value(fields: &HeroFields, field: usize) -> i32 {
        match field {
            0 => fields.tile.0,
            1 => fields.tile.1,
            2 => fields.position.0,
            3 => fields.position.1,
            4 => fields.height,
            5 => fields.shadow,
            6 => fields.facing,
            7 => fields.pixel.0,
            8 => fields.pixel.1,
            _ => 0,
        }
    }

    /// Writes the hero's position (fields 0..=3, the tile or half-tile the
    /// hero slides to), height (field 4), facing (field 6, clamped to `1..=9`
    /// where 5 and no direction change nothing) or pixel offset (fields 7
    /// and 8), queued for the runner. Field 5 of the hero and the followers, the
    /// shadow, changes at once and queues nothing. False for the other fields
    /// and characters.
    fn set_character_field(&mut self, character: usize, field: usize, value: i32) -> bool {
        if field == SHADOW_FIELD {
            return self.set_character_shadow(character, value);
        }
        if character != 0 {
            return false;
        }
        let write = match field {
            0 => HeroWrite::HalfX(value.saturating_mul(2)),
            1 => HeroWrite::HalfY(value.saturating_mul(2)),
            2 => HeroWrite::HalfX(value),
            3 => HeroWrite::HalfY(value),
            4 => HeroWrite::Height(value),
            6 => {
                let key = u8::try_from(value.clamp(1, 9)).unwrap_or(2);
                match Direction::from_numpad(key) {
                    Some(facing) => HeroWrite::Facing(facing),
                    None => return true,
                }
            }
            7 => HeroWrite::PixelX(value),
            8 => HeroWrite::PixelY(value),
            _ => return false,
        };
        match write {
            #[allow(
                clippy::as_conversions,
                reason = "`Direction` is `repr(u8)` with the numpad values as discriminants"
            )]
            HeroWrite::Facing(facing) => self.hero.facing = i32::from(facing as u8),
            HeroWrite::PixelX(x) => self.hero.pixel.0 = x,
            HeroWrite::PixelY(y) => self.hero.pixel.1 = y,
            HeroWrite::HalfX(x) => {
                self.hero.position.0 = x;
                self.hero.tile.0 = if field == 0 { value } else { x.div_euclid(2) };
            }
            HeroWrite::HalfY(y) => {
                self.hero.position.1 = y;
                self.hero.tile.1 = if field == 1 { value } else { y.div_euclid(2) };
            }
            HeroWrite::Height(height) => self.hero.height = height,
        }
        if field <= 3 {
            self.system.insert(
                SYSTEM_HERO_MOVING,
                i32::from(self.hero.position != self.hero.drawn_position),
            );
        }
        self.hero_writes.push(write);
        true
    }

    /// Whether a hero write is waiting for the runner: the hero fields then
    /// hold what an event set, ahead of the player they are applied to.
    pub fn has_hero_writes(&self) -> bool {
        !self.hero_writes.is_empty()
    }

    /// The hero writes made since the last call, oldest first.
    pub fn take_hero_writes(&mut self) -> Vec<HeroWrite> {
        std::mem::take(&mut self.hero_writes)
    }

    /// Queues the graphic file name an event wrote to a character's field 9, for the runner to
    /// apply as a graphic change ([`crate::CharacterChange::Graphic`]).
    pub fn write_graphic(&mut self, target: RouteTarget, name: &str) {
        // Reads later in the same tick see the new name.
        if let RouteTarget::Event(id) = target
            && let Some(sprite) = self.event_sprites.get_mut(&id)
        {
            name.clone_into(sprite);
        }
        self.graphic_writes.push((target, name.to_owned()));
    }
    /// The graphic writes made since the last call, oldest first.
    pub fn take_graphic_writes(&mut self) -> Vec<(RouteTarget, String)> {
        std::mem::take(&mut self.graphic_writes)
    }
    /// Whether a camera write (system variable 104 / 105) waits for the
    /// runner: [`Self::camera`] then holds the position written, ahead of the
    /// scroll it is applied to.
    pub fn has_camera_writes(&self) -> bool {
        !self.camera_writes.is_empty()
    }

    /// The camera writes made since the last call, oldest first.
    pub fn take_camera_writes(&mut self) -> Vec<CameraWrite> {
        std::mem::take(&mut self.camera_writes)
    }

    /// Self variable `n` of `scope`'s event (0 when unset or out of range).
    pub fn self_var(&self, scope: EventScope, n: usize) -> i32 {
        self.self_vars
            .get(&(scope.map_id, scope.event_id))
            .and_then(|vars| vars.get(n))
            .copied()
            .unwrap_or(0)
    }

    /// System variable `n`: unset entries read as 0, except the playing music's volume and pitch
    /// ([`SYSTEM_BGM_VOLUME`], [`SYSTEM_BGM_PITCH`]), which read as 100 %, and the message speed
    /// ([`SYSTEM_MESSAGE_SPEED`]), the message wait ([`SYSTEM_MESSAGE_WAIT`], 1; a game of data
    /// before 3.00 stores 0 at boot, [`crate::SystemInfo::window_defaults`]), the picture text
    /// speed ([`SYSTEM_PICTURE_TEXT_SPEED`], 1,000,000) and the key repeat's waits
    /// ([`SYSTEM_KEY_REPEAT_FIRST`], [`SYSTEM_KEY_REPEAT_NEXT`]) and the choice window's sounds
    /// ([`SYSTEM_CHOICE_CONFIRM_SE`] .. [`SYSTEM_CHOICE_CANCEL_SE`]), which read as Game.exe starts
    /// them, 120, 16, 5 and -1, and the choice cursor ([`SYSTEM_CHOICE_CURSOR`]), -1 while no
    /// choice window is open, and the fog's number, blend mode and opacity ([`DEFAULT_FOG_NUMBER`]
    /// .. [`DEFAULT_FOG_OPACITY`], assumed), and the panorama's number ([`SYSTEM_PANORAMA_NUMBER`],
    /// -1 for none, assumed). The camera's position ([`SYSTEM_CAMERA_X`], [`SYSTEM_CAMERA_Y`]) is
    /// the runner's.
    pub fn system_var(&self, n: u32) -> i32 {
        let unset = match n {
            SYSTEM_CAMERA_X => return self.camera_space.wrap_x(self.camera.0),
            SYSTEM_CAMERA_Y => return self.camera_space.wrap_y(self.camera.1),
            SYSTEM_FRAME_COMMANDS => return i32::try_from(self.frame_commands).unwrap_or(i32::MAX),
            SYSTEM_MOUSE_WHEEL => return self.mouse_wheel.get(),
            SYSTEM_RANDOM_SEED => return i32::from_ne_bytes(self.random.state().to_ne_bytes()),
            SYSTEM_HERO_SHADOW => {
                return self.system.get(&n).map_or(0, |&value| low_word(value));
            }
            SYSTEM_TOUCH_TO_MOUSE => 1,
            SYSTEM_BGM_VOLUME | SYSTEM_BGM_PITCH => FULL_PERCENT,
            SYSTEM_MESSAGE_SPEED => DEFAULT_MESSAGE_SPEED,
            SYSTEM_MESSAGE_WAIT => DEFAULT_MESSAGE_WAIT,
            SYSTEM_PICTURE_TEXT_SPEED => DEFAULT_PICTURE_TEXT_SPEED,
            SYSTEM_FOLLOWER_SPACING => DEFAULT_FOLLOWER_SPACING,
            SYSTEM_KEY_REPEAT_FIRST => DEFAULT_KEY_REPEAT_FIRST,
            SYSTEM_KEY_REPEAT_NEXT => DEFAULT_KEY_REPEAT_NEXT,
            SYSTEM_CHOICE_CONFIRM_SE | SYSTEM_CHOICE_CURSOR_SE | SYSTEM_CHOICE_CANCEL_SE => {
                DEFAULT_CHOICE_SE
            }
            SYSTEM_CHOICE_CURSOR => NO_CHOICE_CURSOR,
            SYSTEM_FOG_NUMBER => DEFAULT_FOG_NUMBER,
            SYSTEM_FOG_BLEND => DEFAULT_FOG_BLEND,
            SYSTEM_FOG_OPACITY => DEFAULT_FOG_OPACITY,
            SYSTEM_PANORAMA_NUMBER => crate::panorama::PANORAMA_NONE,
            _ => 0,
        };
        self.system.get(&n).copied().unwrap_or(unset)
    }

    /// String variable `S[n]`.
    pub fn string(&self, n: u32) -> &str {
        self.strings.get(&n).map_or("", String::as_str)
    }

    /// System string `n`.
    ///
    /// Strings `1..=3` are the keyboard Confirm / Cancel / Sub key names
    ///; until the host stores the active binding they
    /// read as the default bindings. The defaults are a read fallback, not
    /// stored entries, so saves neither carry nor lose them.
    ///
    /// Without an explicit string, `1..=3` name the keyboard key bound in
    /// system variables 52..=54 and `4..=6` the pad button of 55..=57
    /// (`ボタン1`..`ボタン20`, `Button 1`..`Button 20` on a system that is not Japanese,
    /// [`Self::system_language`]), once the host (or an event) set the binding.
    pub fn system_string(&self, n: u32) -> &str {
        if let Some(text) = self.system_strings.get(&n) {
            return text;
        }
        match n {
            SYSTEM_STRING_BASIC_FOLDER => return &self.basic_folder,
            SYSTEM_STRING_OS_LANGUAGE => return self.system_language.name(),
            _ => {}
        }
        let bound = match n {
            1..=6 => n
                .checked_add(51)
                .and_then(|slot| self.system.get(&slot))
                .copied(),
            _ => None,
        };
        match (n, bound) {
            (1..=3, Some(code)) if SYSTEM_KEY_CONFIG_KEYBOARD_CODES.contains(&code) => {
                u8::try_from(code.saturating_sub(*SYSTEM_KEY_CONFIG_KEYBOARD_CODES.start()))
                    .map_or("", dik_name)
            }
            (4..=6, Some(code)) if SYSTEM_KEY_CONFIG_PAD_CODES.contains(&code) => {
                usize::try_from(code.saturating_sub(*SYSTEM_KEY_CONFIG_PAD_CODES.start()))
                    .ok()
                    .and_then(|index| match self.system_language {
                        SystemLanguage::Japanese => PAD_NAMES_JAPANESE.get(index),
                        SystemLanguage::English => PAD_NAMES_ENGLISH.get(index),
                    })
                    .copied()
                    .unwrap_or("")
            }
            _ => default_system_string(n),
        }
    }

    /// Sets system string `n` to `value`: the engine's own write to a
    /// read-only string, as events cannot make it.
    pub fn set_system_string(&mut self, n: u32, value: String) {
        self.system_strings.insert(n, value);
    }

    /// Stores `value` in the string variable `raw` refers to; false if `raw`
    /// is not a string variable.
    pub fn set_string(&mut self, raw: i32, value: &str) -> bool {
        match VarRef::decode(raw) {
            VarRef::String(n) => {
                self.strings.insert(n, value.to_owned());
                true
            }
            // The system strings events write: the title bar override,
            // the message prefix and suffix, and in later builds the fonts.
            VarRef::SystemString(
                n @ (SYSTEM_STRING_TITLE_BAR
                | SYSTEM_STRING_MESSAGE_PREFIX
                | SYSTEM_STRING_MESSAGE_SUFFIX),
            ) => {
                self.system_strings.insert(n, value.to_owned());
                true
            }
            VarRef::SystemString(n)
                if self.font_slot_strings && FONT_SYSTEM_STRINGS.contains(&n) =>
            {
                self.system_strings.insert(n, value.to_owned());
                true
            }
            _ => false,
        }
    }

    /// Adds `ticks` wheel notches (positive: up) for system variable 76 to
    /// read.
    pub fn add_mouse_wheel(&self, ticks: i32) {
        self.mouse_wheel
            .set(self.mouse_wheel.get().saturating_add(ticks));
    }
}

/// The common self variables of one common event: integers in every slot
/// but [`COMMON_SELF_STRINGS`], which hold strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonSelf {
    ints: [i32; COMMON_SELF_COUNT],
    strings: [String; 5],
}

impl Default for CommonSelf {
    fn default() -> Self {
        Self {
            ints: [0; COMMON_SELF_COUNT],
            strings: Default::default(),
        }
    }
}

impl CommonSelf {
    /// `C[n]` as a number (0 for string slots and out of range).
    pub fn int(&self, n: usize) -> i32 {
        if COMMON_SELF_STRINGS.contains(&n) {
            return 0;
        }
        self.ints.get(n).copied().unwrap_or(0)
    }

    /// Sets numeric slot `n`; false for string slots and out of range.
    pub fn set_int(&mut self, n: usize, value: i32) -> bool {
        if COMMON_SELF_STRINGS.contains(&n) {
            return false;
        }
        self.ints.get_mut(n).map(|slot| *slot = value).is_some()
    }

    /// `C[n]` as a string (`""` for numeric slots).
    pub fn string(&self, n: usize) -> &str {
        n.checked_sub(COMMON_SELF_STRINGS.start)
            .and_then(|i| self.strings.get(i))
            .map_or("", String::as_str)
    }

    /// Sets string slot `n`; false for numeric slots.
    pub fn set_string(&mut self, n: usize, value: &str) -> bool {
        if !COMMON_SELF_STRINGS.contains(&n) {
            return false;
        }
        let Some(slot) = n
            .checked_sub(COMMON_SELF_STRINGS.start)
            .and_then(|i| self.strings.get_mut(i))
        else {
            return false;
        };
        value.clone_into(slot);
        true
    }
}

/// The common self variables of every common event, by common event ID.
///
/// One set per common event, kept for the whole game: a call writes its
/// arguments into the callee's set, and the event's parallel run reads the
/// same set. Sample Game CE 39 "Switch Pixel Movement" is "Parallel" on its
/// own `C[99] == 1`, and sets `C[99]` "when called"; `Editor.Lang.dll` names
/// the reference "Common Event Y's Self X / 15000000+100*Y+X". A recursive
/// call therefore shares its caller's set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommonSelves {
    by_event: VarTable<Rc<CommonSelf>>,
}

impl CommonSelves {
    /// Common event `id`'s variables, if any was ever written.
    pub fn get(&self, id: u32) -> Option<&CommonSelf> {
        self.by_event.get(&id).map(Rc::as_ref)
    }

    /// Common event `id`'s variables, created (all 0 and `""`) on first use.
    pub fn get_mut(&mut self, id: u32) -> &mut CommonSelf {
        Rc::make_mut(self.by_event.get_or_insert_with(id, Rc::default))
    }

    /// `C[n]` of common event `id` as a number.
    pub fn int(&self, id: u32, n: usize) -> i32 {
        self.get(id).map_or(0, |cself| cself.int(n))
    }

    /// Every common event's set ever written, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &CommonSelf)> {
        self.by_event.iter().map(|(id, cself)| (id, cself.as_ref()))
    }
}

/// Comparison operators of command 111 and page start conditions, by code.
///
/// From the comments next to Sample Game conditions: `1` "1 or more",
/// "10 or greater"; `2` "0 if the player doesn't have it"; `3` a loss of
/// items (`<= -1`); `4` a negative count (`< 0`); `5` "not -1"; `6` "satisfies
/// the bit"; `0` "if it exceeds".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// Left is greater than right (code 0).
    Greater,
    /// Left is greater than or equal to right (code 1).
    GreaterOrEqual,
    /// Left equals right (code 2).
    Equal,
    /// Left is less than or equal to right (code 3).
    LessOrEqual,
    /// Left is less than right (code 4).
    Less,
    /// Left differs from right (code 5).
    NotEqual,
    /// Every bit of `right` is set in `left`: `left & right == right` (Game.exe's condition test,
    /// in both command 111 and common event start conditions). A `right` of 0 therefore always
    /// holds, and a `right` with several bits needs all of them.
    BitsSet,
}

impl Comparison {
    /// Returns the comparison the code names (0 to 6), or `None` for another code.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Greater,
            1 => Self::GreaterOrEqual,
            2 => Self::Equal,
            3 => Self::LessOrEqual,
            4 => Self::Less,
            5 => Self::NotEqual,
            6 => Self::BitsSet,
            _ => return None,
        })
    }

    /// Returns whether `left` compared to `right` satisfies the comparison.
    pub fn holds(self, left: i32, right: i32) -> bool {
        match self {
            Self::Greater => left > right,
            Self::GreaterOrEqual => left >= right,
            Self::Equal => left == right,
            Self::LessOrEqual => left <= right,
            Self::Less => left < right,
            Self::NotEqual => left != right,
            Self::BitsSet => left & right == right,
        }
    }
}

crate::savestate::codec::persist_struct!(CommonSelf { ints, strings });
crate::savestate::codec::persist_struct!(CommonSelves { by_event });
// The random generator's state is restored apart, through the world's handle
// (`EventWorld::set_random`), in the variables section.
crate::savestate::codec::persist_in_place!(VariableStore {
    globals,
    strings,
    system,
    system_strings,
    self_vars,
    hero,
    event_fields,
    hero_writes,
    event_writes,
    diagonal_sprites,
    graphic_writes,
    camera,
    frame_commands,
    camera_space,
    screen,
    camera_writes,
    mouse_wheel,
    camera_tags
} keep { random, clock, shadows, drawn_shadows, window_position_defaults, pre_v220_system_variables, stored_play_millis, font_slot_strings, layout_resolution_multiplier, system_language, basic_folder,
    event_sprites,
});

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// System variables 1..=4 of `vars`.
    fn window_positions(vars: &VariableStore) -> [i32; 4] {
        [1, 2, 3, 4].map(|n| vars.system_var(n))
    }

    /// Writes -1 to system variables 1..=4 of `vars` and reads them back.
    fn write_minus_one_to_window_positions(vars: &mut VariableStore) -> [i32; 4] {
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        [9_000_001, 9_000_002, 9_000_003, 9_000_004].map(|raw| {
            assert!(vars.set_int(scope, raw, -1));
            vars.get_int(scope, raw)
        })
    }

    #[test]
    fn writing_minus_one_to_a_window_position_resolves_it_in_the_screen_branch() {
        let info = crate::SystemInfo {
            screen_width: 640,
            screen_height: 480,
            tile_size: 32,
            resolution_multiplier: 1,
            legacy_windows: false,
            short_settings: false,
            ..crate::SystemInfo::default()
        };
        let mut vars = VariableStore::new();
        info.apply_window_defaults(&mut vars);
        assert_eq!(window_positions(&vars), [16, 304, 320, 96], "at boot");
        assert_eq!(
            write_minus_one_to_window_positions(&mut vars),
            [16, 304, 320, 96]
        );
    }

    #[test]
    fn writing_minus_one_to_a_window_position_resolves_it_in_the_tile_branch() {
        let info = crate::SystemInfo {
            screen_width: 320,
            screen_height: 240,
            tile_size: 16,
            short_settings: false,
            ..crate::SystemInfo::default()
        }
        .with_legacy_windows(true);
        let mut vars = VariableStore::new();
        info.apply_window_defaults(&mut vars);
        assert_eq!(window_positions(&vars), [8, 152, 160, 85], "at boot");
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        // An event moving the choice window without writing -1 first starts
        // from the resolved default.
        assert!(vars.set_int(scope, 9_000_004, vars.get_int(scope, 9_000_004) + 20));
        assert_eq!(vars.get_int(scope, 9_000_004), 105);
        assert_eq!(
            write_minus_one_to_window_positions(&mut vars),
            [8, 152, 160, 85]
        );
        assert!(vars.set_int(scope, 9_000_004, -1));
        let moved = vars.get_int(scope, 9_000_004) + 70;
        assert!(vars.set_int(scope, 9_000_004, moved));
        assert_eq!(vars.get_int(scope, 9_000_004), 155);
    }

    #[test]
    fn a_new_store_resolves_window_positions_for_the_default_screen() {
        assert_eq!(
            write_minus_one_to_window_positions(&mut VariableStore::new()),
            [8, 152, 160, 48]
        );
    }

    /// The key repeat's waits stay at 1 or more (Game.exe key repeat clamp).
    #[test]
    fn the_key_repeat_waits_are_clamped_to_one_or_more() {
        let mut vars = VariableStore::new();
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        for (n, written, read) in [(15, 0, 1), (16, -5, 1), (15, 24, 24), (16, 7, 7)] {
            assert!(vars.set_int(scope, 9_000_000 + n, written));
            assert_eq!(vars.system_var(n as u32), read, "variable {n}");
        }
    }

    #[test]
    fn a_map_events_character_fields_read_from_the_mirror_the_runner_keeps() {
        let mut vars = VariableStore::new();
        vars.event_fields.insert(
            12,
            HeroFields {
                tile: (7, 6),
                position: (14, 12),
                height: 3,
                drawn_position: (14, 12),
                facing: 4,
                pixel: (0, 0),
                shadow: 2,
            },
        );
        let scope = EventScope {
            map_id: 29,
            event_id: 12,
        };
        // `9190000 + f` is the running event's own field, `9100000 + 10 * e + f` event `e`'s.
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6].map(|field| vars.get_int(scope, 9_190_000 + field)),
            [7, 6, 14, 12, 3, 2, 4]
        );
        assert_eq!(vars.get_int(scope, 9_100_000 + 120), 7);
        assert_eq!(vars.get_int(scope, 9_100_000 + 121), 6);
        // Field 5 is the active page's shadow graphic, raw (255 stays 255).
        assert_eq!(vars.get_int(scope, 9_100_000 + 125), 2);
        vars.event_fields.get_mut(&12).unwrap().shadow = 255;
        assert_eq!(vars.get_int(scope, 9_100_000 + 125), 255);
        assert_eq!(vars.get_int(scope, 9_190_005), 255);
        // No active page: the mirror holds 0.
        vars.event_fields.get_mut(&12).unwrap().shadow = 0;
        assert_eq!(vars.get_int(scope, 9_190_005), 0);
        // Another running event, and an event the map does not have, read 0.
        let other = EventScope {
            event_id: 3,
            ..scope
        };
        assert_eq!(vars.get_int(other, 9_190_000), 0);
        assert_eq!(vars.get_int(scope, 9_100_000 + 10), 0);
    }

    /// A store holding map event 12, and the scope of that event running.
    fn store_with_event_12() -> (VariableStore, EventScope) {
        let mut vars = VariableStore::new();
        vars.event_fields.insert(12, HeroFields::default());
        let scope = EventScope {
            map_id: 29,
            event_id: 12,
        };
        (vars, scope)
    }

    #[test]
    fn writes_to_a_map_events_character_fields_queue_and_show_in_the_mirror() {
        let (mut vars, scope) = store_with_event_12();
        // Tile fields (0, 1) write half tiles twice the value, half-tile fields (2, 3) as given.
        assert!(vars.set_int(scope, 9_100_000 + 120, 5));
        assert!(vars.set_int(scope, 9_100_000 + 121, -3));
        assert!(vars.set_int(scope, 9_100_000 + 122, 11));
        assert!(vars.set_int(scope, 9_100_000 + 123, 13));
        assert!(vars.set_int(scope, 9_100_000 + 124, 9));
        assert!(vars.set_int(scope, 9_100_000 + 125, 0x1_2A));
        assert!(vars.set_int(scope, 9_100_000 + 127, -4));
        assert!(vars.set_int(scope, 9_100_000 + 128, 6));
        let queued = vars
            .take_event_writes()
            .into_iter()
            .map(|w| (w.event_id, w.write))
            .collect::<Vec<_>>();
        assert_eq!(
            queued,
            [
                (12, EventFieldWrite::HalfX(10)),
                (12, EventFieldWrite::HalfY(-6)),
                (12, EventFieldWrite::HalfX(11)),
                (12, EventFieldWrite::HalfY(13)),
                (12, EventFieldWrite::Height(9)),
                (12, EventFieldWrite::Shadow(0x2A)),
                (12, EventFieldWrite::PixelX(-4)),
                (12, EventFieldWrite::PixelY(6)),
            ]
        );
        assert!(vars.take_event_writes().is_empty());
        // Reads later in the same tick see the values: the mirror follows the last write.
        assert_eq!(vars.get_int(scope, 9_190_002), 11);
        assert_eq!(vars.get_int(scope, 9_190_003), 13);
        assert_eq!(vars.get_int(scope, 9_190_004), 9);
        assert_eq!(vars.get_int(scope, 9_190_005), 0x2A);
        assert_eq!(vars.get_int(scope, 9_190_007), -4);
        assert_eq!(vars.get_int(scope, 9_190_008), 6);
        // A tile field keeps the value written, a half-tile field reads its quotient.
        assert_eq!(vars.get_int(scope, 9_190_001), 13_i32.div_euclid(2));
    }

    #[test]
    fn the_running_events_own_fields_write_only_inside_a_map_event() {
        let (mut vars, scope) = store_with_event_12();
        assert!(vars.set_int(scope, 9_190_004, 7));
        assert_eq!(
            vars.take_event_writes()
                .into_iter()
                .map(|w| (w.event_id, w.write))
                .collect::<Vec<_>>(),
            [(12, EventFieldWrite::Height(7))]
        );
        // A common event run from no map event writes nothing.
        let none = EventScope {
            event_id: crate::parallel::NO_MAP_EVENT,
            ..scope
        };
        assert!(!vars.set_int(none, 9_190_004, 7));
        assert!(vars.take_event_writes().is_empty());
    }

    #[test]
    fn a_facing_written_to_a_map_event_clamps_and_drops_diagonals_without_diagonal_sheets() {
        let (mut vars, scope) = store_with_event_12();
        let facing_after = |vars: &mut VariableStore, value: i32| {
            assert!(vars.set_int(scope, 9_190_006, value));
            match vars.take_event_writes().as_slice() {
                [
                    EventCharWrite {
                        write: EventFieldWrite::Facing(facing),
                        ..
                    },
                ] => *facing,
                other => panic!("one facing write expected, got {other:?}"),
            }
        };
        let numpad = |key| Direction::from_numpad(key).unwrap();
        vars.diagonal_sprites = false;
        // 5 and the diagonals turn down; 0 and below clamp to 1 (a diagonal), above 9 to 9.
        for (value, key) in [
            (4, 4),
            (6, 6),
            (8, 8),
            (2, 2),
            (5, 2),
            (7, 2),
            (3, 2),
            (0, 2),
            (99, 2),
        ] {
            assert_eq!(facing_after(&mut vars, value), numpad(key), "value {value}");
        }
        vars.diagonal_sprites = true;
        for (value, key) in [
            (7, 7),
            (1, 1),
            (9, 9),
            (3, 3),
            (5, 2),
            (0, 1),
            (-8, 1),
            (99, 9),
        ] {
            assert_eq!(facing_after(&mut vars, value), numpad(key), "value {value}");
        }
    }

    #[test]
    fn the_zoom_filter_and_next_picture_variables_clamp_to_zero_or_one() {
        let (mut vars, scope) = store_with_event_12();
        for n in [SYSTEM_MAP_ZOOM_SMOOTH, SYSTEM_NEXT_PICTURE_NEAREST] {
            assert_eq!(vars.system_var(n), 0, "boot value of {n}");
            for (written, read) in [(1, 1), (5, 1), (-3, 0), (0, 0)] {
                assert!(vars.set_int(scope, 9_000_000 + i32::try_from(n).unwrap(), written));
                assert_eq!(vars.system_var(n), read, "variable {n} written {written}");
            }
        }
    }

    #[test]
    fn a_cloned_common_selves_copies_a_set_only_when_written() {
        let mut selves = CommonSelves::default();
        selves.get_mut(5).set_int(1, 7);
        let snapshot = selves.clone();
        let shared =
            |a: &CommonSelves, b: &CommonSelves, id| Rc::ptr_eq(&a.by_event[&id], &b.by_event[&id]);
        assert!(shared(&selves, &snapshot, 5));
        selves.get_mut(5).set_int(1, 9);
        assert!(!shared(&selves, &snapshot, 5));
        assert_eq!((selves.int(5, 1), snapshot.int(5, 1)), (9, 7));
        assert!(snapshot.get(6).is_none());
    }

    #[test]
    fn database_references_decode_type_data_and_field() {
        // r = type * 1_000_000 + data * 100 + field above each base.
        let cell = |type_index, data_index, field_index| DbRef {
            type_index,
            data_index,
            field_index,
        };
        assert_eq!(VarRef::decode(1_000_000_000), VarRef::Udb(cell(0, 0, 0)));
        assert_eq!(
            VarRef::decode(1_000_000_000 + 3_000_000 + 12 * 100 + 7),
            VarRef::Udb(cell(3, 12, 7))
        );
        assert_eq!(VarRef::decode(1_100_000_100), VarRef::Cdb(cell(0, 1, 0)));
        assert_eq!(
            VarRef::decode(1_100_000_000 + 99 * 1_000_000 + 9_999 * 100 + 99),
            VarRef::Cdb(cell(99, 9_999, 99))
        );
        assert_eq!(VarRef::decode(1_300_000_042), VarRef::Sdb(cell(0, 0, 42)));
        // Past each range, and between them, nothing is decoded.
        assert_eq!(
            VarRef::decode(1_100_000_000 - 1),
            VarRef::Udb(cell(99, 9_999, 99)),
            "the top of the user range"
        );
        assert_eq!(
            VarRef::decode(999_999_999),
            VarRef::Unsupported(999_999_999)
        );
        assert_eq!(
            VarRef::decode(1_200_000_000),
            VarRef::Unsupported(1_200_000_000)
        );
        assert_eq!(
            VarRef::decode(1_400_000_000),
            VarRef::Unsupported(1_400_000_000)
        );
        assert_eq!(VarRef::decode(i32::MAX), VarRef::Unsupported(i32::MAX));
    }

    const SCOPE: EventScope = EventScope {
        map_id: 1,
        event_id: 12,
    };

    #[test]
    fn writes_to_font_thickness_clamp_to_1_through_10() {
        // `cmovg` clamps to 1, then to 10.
        let mut vars = VariableStore::new();
        for (written, stored) in [(7, 7), (0, 1), (-3, 1), (1, 1), (10, 10), (99, 10)] {
            assert!(vars.set_int(SCOPE, 9_000_125, written));
            assert_eq!(vars.get_int(SCOPE, 9_000_125), stored, "wrote {written}");
        }
        // Other system variables are stored as written.
        assert!(vars.set_int(SCOPE, 9_000_126, 99));
        assert_eq!(vars.get_int(SCOPE, 9_000_126), 99);
    }

    #[test]
    fn decodes_reference_ranges() {
        assert_eq!(VarRef::decode(0), VarRef::Literal(0));
        assert_eq!(VarRef::decode(999_999), VarRef::Literal(999_999));
        assert_eq!(VarRef::decode(-20_000), VarRef::Literal(-20_000));
        assert_eq!(VarRef::decode(i32::MIN), VarRef::Literal(i32::MIN));
        assert_eq!(VarRef::decode(1_100_000), VarRef::SelfVar(0));
        assert_eq!(VarRef::decode(1_100_009), VarRef::SelfVar(9));
        assert_eq!(VarRef::decode(1_100_010), VarRef::Unsupported(1_100_010));
        assert_eq!(VarRef::decode(2_000_000), VarRef::Normal(0));
        assert_eq!(VarRef::decode(2_099_999), VarRef::Normal(99_999));
        // Spare variables 1..9 are plain integers too.
        assert_eq!(VarRef::decode(2_100_000), VarRef::Normal(100_000));
        assert_eq!(VarRef::decode(2_999_999), VarRef::Normal(999_999));
        assert_eq!(VarRef::decode(3_000_000), VarRef::String(0));
        assert_eq!(VarRef::decode(9_000_002), VarRef::System(2));
        assert_eq!(VarRef::decode(9_900_033), VarRef::SystemString(33));
        assert_eq!(VarRef::decode(1_600_000), VarRef::CommonSelf(0));
        assert_eq!(VarRef::decode(1_600_099), VarRef::CommonSelf(99));
        assert_eq!(
            VarRef::decode(9_180_006),
            VarRef::Character {
                character: 0,
                field: 6
            }
        );
        assert_eq!(
            VarRef::decode(9_180_058),
            VarRef::Character {
                character: 5,
                field: 8
            }
        );
        for raw in [1_600_100, 9_200_000, 14_999_999, 16_000_000, i32::MAX] {
            assert_eq!(VarRef::decode(raw), VarRef::Unsupported(raw));
        }
    }

    #[test]
    fn decodes_the_random_range() {
        assert_eq!(VarRef::decode(8_000_000), VarRef::Random(0));
        assert_eq!(VarRef::decode(8_000_100), VarRef::Random(100));
        assert_eq!(VarRef::decode(8_999_999), VarRef::Random(999_999));
        // The ranges either side stay what they were.
        assert_eq!(VarRef::decode(7_999_999), VarRef::Unsupported(7_999_999));
        assert_eq!(VarRef::decode(9_000_000), VarRef::System(0));
    }

    #[test]
    fn a_random_reference_reads_a_value_from_zero_to_its_bound() {
        let store = VariableStore::new();
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        // `8_000_000 + 0` can only be 0.
        assert!((0..50).all(|_| store.get_int(scope, 8_000_000) == 0));
        // `8_000_000 + X` stays in `0..=X`, and every value turns up.
        let mut seen = [false; 6];
        for _ in 0..500 {
            let value = store.get_int(scope, 8_000_005);
            assert!((0..=5).contains(&value), "rolled {value}");
            seen[usize::try_from(value).unwrap_or(0)] = true;
        }
        assert_eq!(seen, [true; 6]);
        // Even the widest bound stays non-negative.
        assert!((0..50).all(|_| store.get_int(scope, 8_999_999) >= 0));
    }

    #[test]
    fn a_random_reference_cannot_be_written() {
        let mut store = VariableStore::new();
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        let before = store.clone();
        assert!(!store.set_int(scope, 8_000_010, 7));
        assert_eq!(store, before);
        assert!((0..50).all(|_| store.get_int(scope, 8_000_010) <= 10));
    }

    #[test]
    fn random_rolls_do_not_change_what_two_stores_compare_as() {
        let (a, b) = (VariableStore::new(), VariableStore::new());
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        a.get_int(scope, 8_000_100);
        assert_eq!(a, b);
    }

    #[test]
    fn decodes_other_common_self_and_event_character_ranges() {
        // CE 218's string slot 5: the Title graphic read by CE 217.
        let title = VarRef::decode(15_021_805);
        assert_eq!(
            title,
            VarRef::OtherCommonSelf {
                common_event: 218,
                slot: 5
            }
        );
        assert!(title.is_string_slot());
        // CE 251's integer slot 3.
        let number = VarRef::decode(15_025_103);
        assert_eq!(
            number,
            VarRef::OtherCommonSelf {
                common_event: 251,
                slot: 3
            }
        );
        assert!(!number.is_string_slot());
        assert!(VarRef::decode(1_600_007).is_string_slot());
        assert!(!VarRef::decode(1_600_010).is_string_slot());
        assert!(!VarRef::decode(2_000_005).is_string_slot());
        assert_eq!(
            VarRef::decode(15_000_000),
            VarRef::OtherCommonSelf {
                common_event: 0,
                slot: 0
            }
        );
        assert_eq!(
            VarRef::decode(15_999_999),
            VarRef::OtherCommonSelf {
                common_event: 9_999,
                slot: 99
            }
        );
        // Map event 15, field 6; the last map event.
        assert_eq!(
            VarRef::decode(9_100_156),
            VarRef::MapEventCharacter {
                event_id: 15,
                field: 6
            }
        );
        assert_eq!(
            VarRef::decode(9_179_999),
            VarRef::MapEventCharacter {
                event_id: 7_999,
                field: 9
            }
        );
        // The hero's facing, and the running event's.
        assert_eq!(
            VarRef::decode(9_180_006),
            VarRef::Character {
                character: 0,
                field: 6
            }
        );
        assert_eq!(
            VarRef::decode(9_190_006),
            VarRef::ThisEventCharacter { field: 6 }
        );
    }

    #[test]
    fn other_event_character_variables_read_zero_and_refuse_writes() {
        let mut vars = VariableStore::new();
        for raw in [15_021_805, 15_025_103] {
            assert_eq!(vars.get_int(SCOPE, raw), 0);
            assert!(!vars.set_int(SCOPE, raw, 7));
            assert_eq!(vars.get_int(SCOPE, raw), 0);
        }
    }

    #[test]
    fn a_character_write_to_an_event_the_mirror_lacks_reads_zero_and_queues_for_the_runner() {
        // The runner drops what no map event takes; the store only reads 0 meanwhile.
        let mut vars = VariableStore::new();
        for raw in [9_100_156, 9_190_006] {
            assert!(vars.set_int(SCOPE, raw, 7));
            assert_eq!(vars.get_int(SCOPE, raw), 0);
        }
        assert_eq!(vars.take_event_writes().len(), 2);
    }

    #[test]
    fn character_field_5_writes_the_hero_and_follower_shadows() {
        let mut vars = VariableStore::new();
        let followers = [9_180_015, 9_180_025, 9_180_035, 9_180_045, 9_180_055];
        let read = |vars: &VariableStore| followers.map(|raw| vars.get_int(SCOPE, raw));

        assert_eq!((vars.get_int(SCOPE, 9_180_005), read(&vars)), (0, [0; 5]));
        // Boot followers inherit, so they follow a hero write.
        assert!(vars.set_int(SCOPE, 9_180_005, 256 + 3));
        assert_eq!((vars.get_int(SCOPE, 9_180_005), read(&vars)), (3, [3; 5]));
        for (raw, value) in followers.into_iter().zip([7, -2, -1, -100, 255]) {
            assert!(vars.set_int(SCOPE, raw, value));
        }
        // -1 inherits, anything lower is suppressed.
        assert_eq!(read(&vars), [7, 255, 3, 255, 255]);
        assert!(vars.set_int(SCOPE, 9_180_005, 4));
        assert_eq!(read(&vars), [7, 255, 4, 255, 255]);
    }

    #[test]
    fn character_variables_read_and_write_the_hero_fields() {
        // 9,180,000 + character * 10 + field.
        let mut vars = VariableStore::new();
        vars.hero = HeroFields {
            tile: (4, 5),
            position: (9, 11),
            height: 3,
            drawn_position: (9, 11),
            facing: 8,
            pixel: (-2, 7),
            shadow: 0,
        };
        let read = |vars: &VariableStore, field: i32| vars.get_int(SCOPE, 9_180_000 + field);
        let fields: Vec<i32> = (0..9).map(|field| read(&vars, field)).collect();
        assert_eq!(fields, [4, 5, 9, 11, 3, 0, 8, -2, 7]);
        assert_eq!(read(&vars, 9), 0);
        // Followers keep their shadow only: the other fields read 0 and take no writes.
        assert_eq!(vars.get_int(SCOPE, 9_180_016), 0);
        assert!(!vars.set_int(SCOPE, 9_180_016, 4));

        assert!(vars.set_int(SCOPE, 9_180_006, 6));
        assert!(vars.set_int(SCOPE, 9_180_007, 0));
        assert!(vars.set_int(SCOPE, 9_180_008, 3));
        assert_eq!((read(&vars, 6), read(&vars, 7), read(&vars, 8)), (6, 0, 3));
        assert_eq!(
            vars.take_hero_writes(),
            [
                HeroWrite::Facing(Direction::Right),
                HeroWrite::PixelX(0),
                HeroWrite::PixelY(3)
            ]
        );
        assert!(vars.take_hero_writes().is_empty());
        // The position fields set the target the runner slides the hero to.
        assert!(vars.set_int(SCOPE, 9_180_000, 1));
        assert_eq!((read(&vars, 0), read(&vars, 2)), (1, 2));
        assert_eq!(vars.system_var(SYSTEM_HERO_MOVING), 1);
        assert!(vars.set_int(SCOPE, 9_180_001, -3));
        assert_eq!((read(&vars, 1), read(&vars, 3)), (-3, -6));
        assert!(vars.set_int(SCOPE, 9_180_002, 9));
        assert!(vars.set_int(SCOPE, 9_180_003, 11));
        assert_eq!(
            [
                read(&vars, 0),
                read(&vars, 1),
                read(&vars, 2),
                read(&vars, 3)
            ],
            [4, 5, 9, 11]
        );
        assert_eq!(
            vars.system_var(SYSTEM_HERO_MOVING),
            0,
            "back on the drawn position"
        );
        assert!(vars.set_int(SCOPE, 9_180_003, 13));
        assert_eq!((read(&vars, 1), read(&vars, 3)), (6, 13));
        assert_eq!(vars.system_var(SYSTEM_HERO_MOVING), 1);
        assert!(vars.set_int(SCOPE, 9_180_004, 12));
        assert_eq!(read(&vars, 4), 12);
        assert_eq!(
            vars.take_hero_writes(),
            [
                HeroWrite::HalfX(2),
                HeroWrite::HalfY(-6),
                HeroWrite::HalfX(9),
                HeroWrite::HalfY(11),
                HeroWrite::HalfY(13),
                HeroWrite::Height(12),
            ]
        );
        // A direction the facing cannot take (5, or none) changes nothing.
        assert!(vars.set_int(SCOPE, 9_180_006, 5));
        assert_eq!(read(&vars, 6), 6);
        assert!(vars.take_hero_writes().is_empty());
    }

    #[test]
    fn bgm_volume_and_pitch_read_100_until_set() {
        // System variables 95 / 96; other system variables read 0.
        let mut vars = VariableStore::new();
        assert_eq!(vars.get_int(SCOPE, 9_000_095), 100);
        assert_eq!(vars.get_int(SCOPE, 9_000_096), 100);
        assert_eq!(vars.get_int(SCOPE, 9_000_097), 0);
        assert!(vars.set_int(SCOPE, 9_000_095, 60));
        assert!(vars.set_int(SCOPE, 9_000_096, 0));
        assert_eq!(vars.get_int(SCOPE, 9_000_095), 60);
        assert_eq!(vars.get_int(SCOPE, 9_000_096), 0, "set, not unset");
        assert_eq!(vars.system_var(SYSTEM_BGM_VOLUME), 60);
    }

    /// The 320 x 240 screen over a 40 x 30 map of 16-pixel tiles (640 x 480).
    fn camera_vars() -> VariableStore {
        let mut vars = VariableStore::new();
        vars.camera_space = CameraSpace {
            map: (640, 480),
            screen: (320, 240),
            tile: 16,
        };
        vars
    }

    #[test]
    fn camera_variables_clamp_a_write_to_the_map_less_the_screen() {
        // System variables 104 / 105: X in [0, W * ts - screen
        // width], Y in [0, H * ts - screen height + 1].
        let mut vars = camera_vars();
        for (raw, value, read) in [
            (9_000_104, 100, 100),
            (9_000_104, 9_999, 320),
            (9_000_104, -7, 0),
            (9_000_105, 100, 100),
            (9_000_105, 9_999, 241),
            (9_000_105, -1, 0),
        ] {
            assert!(vars.set_int(SCOPE, raw, value));
            assert_eq!(vars.get_int(SCOPE, raw), read, "{raw} = {value}");
        }
    }

    #[test]
    fn camera_variables_read_0_after_a_write_on_a_map_narrower_than_the_screen() {
        let mut vars = camera_vars();
        vars.camera_space.map = (200, 100);
        assert!(vars.set_int(SCOPE, 9_000_104, 50));
        assert!(vars.set_int(SCOPE, 9_000_105, 50));
        assert_eq!(vars.get_int(SCOPE, 9_000_104), 0);
        assert_eq!(vars.get_int(SCOPE, 9_000_105), 0);
    }

    #[test]
    fn camera_writes_are_queued_clamped_for_the_runner() {
        let mut vars = camera_vars();
        vars.set_int(SCOPE, 9_000_104, 9_999);
        vars.set_int(SCOPE, 9_000_105, 30);
        assert_eq!(
            vars.take_camera_writes(),
            [CameraWrite::X(320), CameraWrite::Y(30)]
        );
        assert!(vars.take_camera_writes().is_empty());
    }

    #[test]
    fn camera_variables_read_the_position_wrapped_by_the_map() {
        // X: `% (W * ts)`, minus `W * ts` while above `(W - 10) * ts`;
        // Y: `% (H * ts)`, minus `H * ts` while above `(H - 1) * ts`.
        let mut vars = camera_vars();
        vars.camera = (100, 200);
        assert_eq!(vars.get_int(SCOPE, 9_000_104), 100);
        assert_eq!(vars.get_int(SCOPE, 9_000_105), 200);
        vars.camera = (600, 470);
        assert_eq!(vars.get_int(SCOPE, 9_000_104), -40);
        assert_eq!(vars.get_int(SCOPE, 9_000_105), 470 - 480);
        vars.camera = (700, 500);
        assert_eq!(vars.get_int(SCOPE, 9_000_104), 60);
        assert_eq!(vars.get_int(SCOPE, 9_000_105), 20);
        // No map yet: the position as it is.
        let mut none = VariableStore::new();
        none.camera = (5, 6);
        assert_eq!(none.get_int(SCOPE, 9_000_104), 5);
    }

    #[test]
    fn system_variable_36_and_character_variable_9180005_are_one_16_bit_field() {
        const SYS: i32 = 9_000_036;
        const HERO: i32 = 9_180_005;
        const FIRST_FOLLOWER: i32 = 9_180_015;
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        let mut vars = VariableStore::new();
        let reads =
            |vars: &VariableStore| [SYS, HERO, FIRST_FOLLOWER].map(|raw| vars.get_int(scope, raw));
        assert_eq!(reads(&vars), [0, 0, 0], "boot");
        // Written through, then (system variable, character variable, first follower): the
        // variable reads the signed word, the shadow its low byte, and a follower at -1
        // takes the hero's.
        for (raw, value, want) in [
            (SYS, 3, [3, 3, 3]),
            (SYS, -2, [-2, 254, 254]),
            (SYS, 0x1_8001, [-32767, 1, 1]),
            (HERO, 300, [300, 44, 44]),
            (HERO, -1, [-1, 255, 255]),
            (HERO, 0x1_0007, [7, 7, 7]),
            (SYS, 255, [255, 255, 255]),
        ] {
            assert!(vars.set_int(scope, raw, value));
            assert_eq!(reads(&vars), want, "{raw} = {value}");
            let shadow = u8::try_from(want[1]).unwrap();
            assert_eq!(vars.hero_shadow(), shadow);
            assert_eq!(vars.follower_shadow(0), shadow);
            assert_eq!(vars.hero.shadow, want[1]);
        }
        assert_eq!(vars.hero_shadow(), crate::NO_SHADOW);
        // A follower with a shadow of its own keeps it.
        assert!(vars.set_int(scope, FIRST_FOLLOWER, 9));
        assert!(vars.set_int(scope, SYS, 2));
        assert_eq!(reads(&vars), [2, 2, 9]);
    }

    #[test]
    fn the_hero_shadow_syncs_only_from_a_held_system_variable_36() {
        let mut vars = VariableStore::new();
        vars.shadows.hero = 4;
        vars.sync_hero_shadow_from_system();
        assert_eq!(vars.hero_shadow(), 4);
        // What a loaded save puts in the table, wider than the field.
        vars.system.insert(SYSTEM_HERO_SHADOW, 0x1_FFFE);
        assert_eq!(vars.system_var(SYSTEM_HERO_SHADOW), -2);
        vars.sync_hero_shadow_from_system();
        assert_eq!((vars.hero_shadow(), vars.hero.shadow), (254, 254));
    }

    #[test]
    fn system_variable_110_seeds_the_random_references() {
        const SEED: i32 = 9_000_110;
        const ROLL: i32 = 8_000_000 + 1_000;
        let rolls = |vars: &VariableStore| {
            (0..8)
                .map(|_| vars.get_int(SCOPE, ROLL))
                .collect::<Vec<_>>()
        };
        let mut vars = VariableStore::new();
        assert!(vars.set_int(SCOPE, SEED, 1234));
        assert_eq!(vars.get_int(SCOPE, SEED), 1234, "a read gives the seed");
        let first = rolls(&vars);
        assert_ne!(vars.get_int(SCOPE, SEED), 1234, "a roll steps the state");
        // Re-seeding replays the same numbers.
        vars.set_int(SCOPE, SEED, 1234);
        assert_eq!(rolls(&vars), first);
        let mut other = VariableStore::new();
        other.set_int(SCOPE, SEED, 1234);
        assert_eq!(rolls(&other), first);
        assert!(first.iter().all(|n| (0..=1_000).contains(n)));
        // A seed with the high bit set keeps its bits.
        vars.set_int(SCOPE, SEED, -5);
        assert_eq!(vars.get_int(SCOPE, SEED), -5);
    }

    #[test]
    fn resolves_literals_globals_and_self_variables() {
        let mut vars = VariableStore::new();
        assert_eq!(vars.get_int(SCOPE, 42), 42);
        assert_eq!(vars.get_int(SCOPE, 2_000_005), 0, "unset");
        assert!(vars.set_int(SCOPE, 2_000_005, 7));
        assert_eq!(vars.get_int(SCOPE, 2_000_005), 7);
        assert!(vars.set_int(SCOPE, 1_100_003, -4));
        assert_eq!(vars.get_int(SCOPE, 1_100_003), -4);
        assert_eq!(vars.self_var(SCOPE, 3), -4);
        // Self variables belong to one event of one map.
        let other_event = EventScope {
            event_id: 13,
            ..SCOPE
        };
        let other_map = EventScope { map_id: 2, ..SCOPE };
        assert_eq!(vars.get_int(other_event, 1_100_003), 0);
        assert_eq!(vars.get_int(other_map, 1_100_003), 0);
        assert!(vars.set_int(SCOPE, 9_000_004, 150));
        assert_eq!(vars.get_int(SCOPE, 9_000_004), 150);
        // Literals and unsupported references cannot be written.
        assert!(!vars.set_int(SCOPE, 5, 1));
        assert!(!vars.set_int(SCOPE, 1_600_000, 1));
        assert!(!vars.set_int(SCOPE, 3_000_000, 1));
        assert_eq!(vars.get_int(SCOPE, 1_600_000), 0);
        assert_eq!(vars.self_var(SCOPE, 99), 0);
    }

    #[test]
    fn map_event_self_variables_name_their_event() {
        // `1_000_000 + 10 * event + slot` is a self variable
        // of that event on the current map.
        assert_eq!(
            VarRef::decode(1_000_000),
            VarRef::MapEventSelf {
                event_id: 0,
                slot: 0
            }
        );
        assert_eq!(
            VarRef::decode(1_000_163),
            VarRef::MapEventSelf {
                event_id: 16,
                slot: 3
            }
        );
        assert_eq!(
            VarRef::decode(1_099_999),
            VarRef::MapEventSelf {
                event_id: 9_999,
                slot: 9
            }
        );
        assert_eq!(VarRef::decode(1_100_000), VarRef::SelfVar(0));
    }

    #[test]
    fn cross_event_self_variables_share_the_relative_table() {
        let mut vars = VariableStore::new();
        // Event 12's own `1_100_000 + 2` is event 12's `1_000_122`.
        assert!(vars.set_int(SCOPE, 1_100_002, 5));
        assert_eq!(vars.get_int(SCOPE, 1_000_122), 5);
        // Event 16's slot 0 is written from another event's scope.
        assert!(vars.set_int(SCOPE, 1_000_160, 1));
        let sixteen = EventScope {
            event_id: 16,
            ..SCOPE
        };
        assert_eq!(vars.get_int(sixteen, 1_100_000), 1);
        assert_eq!(vars.self_var(sixteen, 0), 1);
        // On the current map only.
        let other_map = EventScope {
            map_id: 2,
            event_id: 16,
        };
        assert_eq!(vars.get_int(other_map, 1_000_160), 0);
    }

    #[test]
    fn common_self_variables_split_numbers_and_strings() {
        let mut cself = CommonSelf::default();
        assert!(cself.set_int(0, 17) && cself.set_int(99, -1));
        assert_eq!((cself.int(0), cself.int(99), cself.int(100)), (17, -1, 0));
        assert!(!cself.set_int(8, 1) && !cself.set_int(100, 1));
        assert!(cself.set_string(8, "Tasty Bread"));
        assert_eq!((cself.string(8), cself.int(8)), ("Tasty Bread", 0));
        assert!(!cself.set_string(10, "x"));
        assert_eq!((cself.string(10), cself.string(4)), ("", ""));
    }

    #[test]
    fn common_selves_persist_per_event() {
        let mut selves = CommonSelves::default();
        assert_eq!(selves.int(39, 99), 0);
        assert!(selves.get(39).is_none());
        assert!(selves.get_mut(39).set_int(99, 1));
        assert!(selves.get_mut(48).set_string(5, "Save/System.sav"));
        assert_eq!((selves.int(39, 99), selves.int(48, 99)), (1, 0));
        assert_eq!(selves.get(48).map(|c| c.string(5)), Some("Save/System.sav"));
    }

    #[test]
    fn stores_strings() {
        let mut vars = VariableStore::new();
        assert_eq!(vars.string(0), "");
        assert!(vars.set_string(3_000_000, "Eat here"));
        assert_eq!(vars.string(0), "Eat here");
        assert!(!vars.set_string(2_000_000, "x"));
        assert_eq!(vars.get_int(SCOPE, 3_000_000), 0, "not a number");
    }

    #[test]
    fn compares() {
        use Comparison::*;
        let cases = [
            (0, Greater, [false, false, true]),
            (1, GreaterOrEqual, [false, true, true]),
            (2, Equal, [false, true, false]),
            (3, LessOrEqual, [true, true, false]),
            (4, Less, [true, false, false]),
            (5, NotEqual, [true, false, true]),
        ];
        for (code, op, expected) in cases {
            assert_eq!(Comparison::from_code(code), Some(op));
            // left = 0, 1, 2 against right = 1
            let got = [0, 1, 2].map(|left| op.holds(left, 1));
            assert_eq!(got, expected, "{op:?}");
        }
        assert!(BitsSet.holds(0b110, 0b010) && !BitsSet.holds(0b100, 0b011));
        assert_eq!(Comparison::from_code(7), None);
        assert_eq!(Comparison::from_code(-1), None);
    }

    #[test]
    fn the_bit_comparison_needs_every_bit_of_the_right_side() {
        use Comparison::BitsSet;
        // Game.exe: `(left & right) == right`.
        assert!(BitsSet.holds(0b011, 0b011));
        assert!(BitsSet.holds(0b111, 0b011));
        assert!(
            !BitsSet.holds(0b010, 0b011),
            "one of two bits is not enough"
        );
        // No bit asked for: always true, whatever the variable holds.
        assert!(BitsSet.holds(0, 0) && BitsSet.holds(-5, 0));
        // The sign bit and negative masks.
        assert!(BitsSet.holds(-1, -2) && !BitsSet.holds(1, -2));
    }

    #[test]
    fn the_wheel_variable_collects_notches_and_a_read_takes_them() {
        let mut vars = VariableStore::new();
        let raw = 9_000_076;
        assert_eq!(vars.get_int(SCOPE, raw), 0);
        vars.add_mouse_wheel(2);
        vars.add_mouse_wheel(-5);
        vars.add_mouse_wheel(1);
        assert_eq!(
            vars.system_var(76),
            -2,
            "a look from the host takes nothing"
        );
        assert_eq!(vars.get_int(SCOPE, raw), -2, "the event reads the sum");
        assert_eq!(vars.get_int(SCOPE, raw), 0, "and has taken it");
        vars.add_mouse_wheel(i32::MAX);
        vars.add_mouse_wheel(1);
        assert_eq!(vars.get_int(SCOPE, raw), i32::MAX, "saturates");
        // An event may write it, which sets what is left.
        assert!(vars.set_int(SCOPE, raw, 4));
        assert_eq!(vars.get_int(SCOPE, raw), 4);
    }

    #[test]
    fn touch_conversion_is_on_until_the_game_turns_it_off() {
        let mut vars = VariableStore::new();
        assert_eq!(vars.system_var(163), 1);
        assert!(vars.set_int(SCOPE, 9_000_163, 0));
        assert_eq!(vars.get_int(SCOPE, 9_000_163), 0);
        assert!(vars.set_int(SCOPE, 9_000_163, 1));
        assert_eq!(vars.get_int(SCOPE, 9_000_163), 1);
    }

    #[test]
    fn key_name_system_strings_default_without_being_stored() {
        let mut vars = VariableStore::new();
        assert_eq!(vars.system_string(1), "SPACE");
        assert_eq!(vars.system_string(2), "ESC");
        assert_eq!(vars.system_string(3), "S");
        assert_eq!(vars.system_string(4), "");
        assert!(vars.system_strings.is_empty(), "a read fallback only");
        vars.set_system_string(1, "Enter".to_owned());
        assert_eq!(vars.system_string(1), "Enter");
    }

    #[test]
    fn master_volumes_clamp_to_zero_or_more() {
        let mut vars = VariableStore::new();
        for n in 100..=102 {
            assert!(vars.set_int(SCOPE, 9_000_000 + n, -5));
            assert_eq!(vars.get_int(SCOPE, 9_000_000 + n), 0, "variable {n}");
            assert!(vars.set_int(SCOPE, 9_000_000 + n, 250));
            assert_eq!(vars.get_int(SCOPE, 9_000_000 + n), 250, "no upper clamp");
        }
    }

    #[test]
    fn window_scaling_mode_clamps_to_zero_or_one() {
        let mut vars = VariableStore::new();
        assert!(vars.set_int(SCOPE, 9_000_140, 7));
        assert_eq!(vars.get_int(SCOPE, 9_000_140), 1);
        assert!(vars.set_int(SCOPE, 9_000_140, -3));
        assert_eq!(vars.get_int(SCOPE, 9_000_140), 0);
    }

    #[test]
    fn keyboard_key_config_ignores_out_of_range_writes() {
        let mut vars = VariableStore::new();
        vars.system.insert(52, 144);
        for bad in [99, 356, 0, -1, 301_000] {
            vars.set_int(SCOPE, 9_000_052, bad);
            assert_eq!(vars.get_int(SCOPE, 9_000_052), 144, "write of {bad}");
        }
        vars.set_int(SCOPE, 9_000_052, 100);
        assert_eq!(vars.get_int(SCOPE, 9_000_052), 100);
        vars.set_int(SCOPE, 9_000_052, 355);
        assert_eq!(vars.get_int(SCOPE, 9_000_052), 355);
    }

    #[test]
    fn keyboard_key_config_swaps_on_collision() {
        let mut vars = VariableStore::new();
        for (n, code) in [(52, 144), (53, 145), (54, 146)] {
            vars.system.insert(n, code);
        }
        // Confirm takes X, which Cancel held: Cancel takes Confirm's old Z.
        vars.set_int(SCOPE, 9_000_052, 145);
        assert_eq!(vars.get_int(SCOPE, 9_000_052), 145);
        assert_eq!(vars.get_int(SCOPE, 9_000_053), 144);
        assert_eq!(vars.get_int(SCOPE, 9_000_054), 146);
        // Rewriting a slot with its own value changes nothing.
        vars.set_int(SCOPE, 9_000_054, 146);
        assert_eq!(vars.get_int(SCOPE, 9_000_054), 146);
        assert_eq!(vars.get_int(SCOPE, 9_000_052), 145);
    }

    #[test]
    fn pad_key_config_accepts_pad_codes_and_swaps_on_collision() {
        let mut vars = VariableStore::new();
        for (n, code) in [(55, 301), (56, 302), (57, 303)] {
            vars.system.insert(n, code);
        }
        for bad in [300, 321, 144] {
            vars.set_int(SCOPE, 9_000_055, bad);
            assert_eq!(vars.get_int(SCOPE, 9_000_055), 301, "write of {bad}");
        }
        vars.set_int(SCOPE, 9_000_055, 303);
        assert_eq!(vars.get_int(SCOPE, 9_000_055), 303);
        assert_eq!(vars.get_int(SCOPE, 9_000_057), 301);
        vars.set_int(SCOPE, 9_000_056, 320);
        assert_eq!(vars.get_int(SCOPE, 9_000_056), 320);
    }

    #[test]
    fn key_name_system_strings_follow_the_key_config() {
        let mut vars = VariableStore::new();
        for (n, code) in [
            (52, 144),
            (53, 145),
            (54, 146),
            (55, 301),
            (56, 302),
            (57, 320),
        ] {
            vars.system.insert(n, code);
        }
        assert_eq!(vars.system_string(1), "Z");
        assert_eq!(vars.system_string(2), "X");
        assert_eq!(vars.system_string(3), "C");
        for (language, pads) in [
            (SystemLanguage::Japanese, ["ボタン1", "ボタン2", "ボタン20"]),
            (
                SystemLanguage::English,
                ["Button 1", "Button 2", "Button 20"],
            ),
        ] {
            vars.system_language = language;
            assert_eq!([4, 5, 6].map(|n| vars.system_string(n)), pads);
            assert_eq!([1, 2, 3].map(|n| vars.system_string(n)), ["Z", "X", "C"]);
        }
        vars.set_int(SCOPE, 9_000_052, 100 + 0x39);
        assert_eq!(vars.system_string(1), "SPACE");
        vars.set_int(SCOPE, 9_000_053, 100 + 0x01);
        assert_eq!(vars.system_string(2), "ESC");
        // An explicit host string wins over the derived name.
        vars.set_system_string(3, "Custom".to_owned());
        assert_eq!(vars.system_string(3), "Custom");
    }

    #[test]
    fn key_name_system_strings_fall_back_when_the_binding_is_invalid() {
        let mut vars = VariableStore::new();
        vars.system.insert(52, 5);
        vars.system.insert(55, 5);
        assert_eq!(vars.system_string(1), "SPACE");
        assert_eq!(vars.system_string(4), "");
    }

    #[test]
    fn events_write_the_title_bar_string_and_no_other_system_string() {
        let mut vars = VariableStore::new();
        assert!(vars.set_string(9_900_060, "<TITLE> *"));
        assert_eq!(vars.system_string(60), "<TITLE> *");
        assert!(
            !vars.set_string(9_900_033, "x"),
            "the playing BGM is read-only"
        );
        assert_eq!(vars.system_string(33), "");
    }

    #[test]
    fn events_write_the_font_strings_only_where_the_build_has_them() {
        let mut vars = VariableStore::new();
        assert!(!vars.set_string(9_900_063, "Bold"), "an earlier build");
        assert_eq!(vars.system_string(63), "");
        vars.font_slot_strings = true;
        for n in [62, 63, 64, 65, 67] {
            assert!(vars.set_string(9_900_000 + n, "Bold"), "{n}");
        }
        assert_eq!(vars.system_string(67), "Bold");
        assert!(!vars.set_string(9_900_066, "x"), "66 names no font");
    }

    #[test]
    fn events_write_the_message_prefix_and_suffix() {
        let mut vars = VariableStore::new();
        assert!(vars.set_string(9_900_026, "<<"));
        assert!(vars.set_string(9_900_027, ">>"));
        assert_eq!(vars.system_string(SYSTEM_STRING_MESSAGE_PREFIX), "<<");
        assert_eq!(vars.system_string(SYSTEM_STRING_MESSAGE_SUFFIX), ">>");
        assert!(
            !vars.set_string(9_900_025, "x"),
            "the shown message text is read-only"
        );
        assert!(
            !vars.set_string(9_900_028, "x"),
            "only 26 and 27 of the neighbours are writable"
        );
    }
}
