//! The read-only system variables: values Game.exe answers from its own
//! state, which events read but cannot write.
//!
//! Confirmed in Game.exe: the system variable getter
//! answers 111..=119 from engine globals, and the setter has no
//! case for them, so a write is dropped without an error. The editor labels
//! the same entries `[RO]` (`Editor.Lang.SystemValue.txt`).
//!
//! | Variable | Name | Game.exe source |
//! |---|---|---|
//! | 111 | Window Active? (1: Yes) | window state |
//! | 112 | Test Play? (1: Yes) | global |
//! | 114 | Adjusted Version (x100) | `Game.dat` word 15, as `i16`; reads 0 for data an editor before 3.50 saved |
//! | 115 | Game.exe Version (x100) | `VS_FIXEDFILEINFO`: major * 100 + minor / 10 |
//! | 116 | Screen Width | `Game.dat` word 16 (drawn width / multiplier) |
//! | 117 | Screen Height | `Game.dat` word 17 (drawn height / multiplier) |
//! | 118 | Tile Size | `Game.dat` settings byte 0, as `i8` |
//! | 119 | Screen Resolution Multiplier | global, 1 or 2 |
//! | 156 | Character Movement Unit (0: 0.5 / 1: 1) | `Game.dat` settings byte 8, as `i8` |
//! | 157 | Letter Spacing (px) | `Game.dat` settings byte 10, as `i8` |
//! | 159 | Choice Separation (px) | `Game.dat` settings byte 12, as `i8` |
//!
//! It also gives the window system variables their starting values
//! ([`SystemInfo::window_defaults`]), which events can change.

use wolf_parsers::{WolfEncoding, WolfGameDat};

use crate::actor::CharacterSettings;
use crate::compat::{CompatProfile, DEFAULT_FONT_LANGUAGE, TOUCH_ON_REFUSED_STEP_VERSION};
use crate::contact::StepUnit;
use crate::player::DEFAULT_SPEED_TABLE;
use crate::save::NATIVE_MAGICS;
use crate::variables::VariableStore;

/// Game.exe 3.691's version as system variable 115 reports it: the file
/// version's major part times 100 plus its minor part divided by 10
/// (`3.691` → `3 * 100 + 691 / 10`).
pub const GAME_EXE_VERSION: i32 = 369;

/// System variable 111 "Window Active? (1: Yes)", which the host keeps up
/// to date.
pub const SYSTEM_WINDOW_ACTIVE: u32 = 111;
/// 116 / 117 / 118: the screen's width and height and the tile size, in
/// pixels ([`SystemInfo::apply`]).
pub const SYSTEM_SCREEN_WIDTH: u32 = 116;
/// System variable 117, the screen height in pixels.
pub const SYSTEM_SCREEN_HEIGHT: u32 = 117;
/// System variable 118, the tile size in pixels.
pub const SYSTEM_TILE_SIZE: u32 = 118;
/// 84: the screen resolution as a mode, 0 for 320 x 240, 1 for 640 x 480,
/// 2 for 800 x 600 and -1 for any other size. The tile size has no part in
/// it; the name is kept for API compatibility.
pub const SYSTEM_TILE_SIZE_MODE: u32 = 84;
/// 100..=102: the master volumes of BGM, BGS and SE, which start at 100.
pub const SYSTEM_MASTER_VOLUMES: std::ops::RangeInclusive<u32> = 100..=102;
/// 102: the master volume of sound effects and the synthetic voice.
pub const SYSTEM_SE_MASTER_VOLUME: u32 = 102;
/// What the master volumes start at.
const MASTER_VOLUME: i32 = 100;
/// 52..=54: the keyboard Confirm / Cancel / Sub bindings, `100 + DIK_*` (a
/// code in [`SYSTEM_KEY_CONFIG_KEYBOARD_CODES`]).
pub const SYSTEM_KEY_CONFIG_KEYBOARD: std::ops::RangeInclusive<u32> = 52..=54;
/// 55..=57: the gamepad Confirm / Cancel / Sub bindings, pad button codes
/// `301..=320` ([`SYSTEM_KEY_CONFIG_PAD_CODES`]).
pub const SYSTEM_KEY_CONFIG_PAD: std::ops::RangeInclusive<u32> = 55..=57;
/// The codes a keyboard binding (52..=54) accepts: `100 + DIK_*`.
pub const SYSTEM_KEY_CONFIG_KEYBOARD_CODES: std::ops::RangeInclusive<i32> = 100..=355;
/// The codes a pad binding (55..=57) accepts: pad buttons 1..=20.
pub const SYSTEM_KEY_CONFIG_PAD_CODES: std::ops::RangeInclusive<i32> = 301..=320;
/// The keyboard bindings a game starts with: Z, X and C (`100 + DIK_Z/X/C`).
pub const DEFAULT_KEY_CONFIG_KEYBOARD: [i32; 3] = [144, 145, 146];
/// The pad bindings a game starts with: pad buttons 1, 2 and 3.
pub const DEFAULT_KEY_CONFIG_PAD: [i32; 3] = [301, 302, 303];
/// 140: the window scaling mode, 0 for sharp (nearest) and 1 for smooth.
pub const SYSTEM_WINDOW_SCALING: u32 = 140;
/// 122, "Map & Event Zoom Smooth": a zoomed map is drawn bilinear when 1,
/// nearest (the boot value 0). Writes clamp to `0..=1`.
pub const SYSTEM_MAP_ZOOM_SMOOTH: u32 = 122;
/// 123, "Next Picture Crisp": a picture shown while it is 1 is always scaled
/// nearest, whatever the picture filter setting. Writes clamp to `0..=1`.
pub const SYSTEM_NEXT_PICTURE_NEAREST: u32 = 123;

/// System variable 125 "Font Thickness (1-10)": the
/// `Thick` every text window hands `DxLib`, which Windows sees as a font
/// weight of `Thick * 100`. Writes clamp to `1..=10`.
pub const SYSTEM_FONT_THICKNESS: u32 = 125;

/// System variable 0 "Face Graphic Index": the number of the `@<digits>`
/// line a message started with, which the game's
/// message window common event reads.
pub const SYSTEM_FACE_GRAPHIC_INDEX: u32 = 0;

/// System variable 12 "Message Showing? (1: Yes)": 1
/// while a message or choice window is open, kept by the
/// [`crate::EventRunner`].
pub const SYSTEM_MESSAGE_SHOWING: u32 = 12;

/// System variable 66 "Background (Panorama) Number": the panorama shown,
/// `-1` none, `n >= 0` the row of `SysDatabase` type 13
/// ([`crate::PANORAMA_IMAGE_TYPE`]), `-3` the map's own file. A map
/// transfer writes it and a script's write switches the panorama
///. Reads `-1` before anything sets it
/// ([`crate::PANORAMA_NONE`]; assumed, the constructor's value is not confirmed).
pub const SYSTEM_PANORAMA_NUMBER: u32 = 66;

/// System variable 77: the year of the date (`tm_year + 1900`), read-only; the host keeps
/// 77..=82 at the clock's reading.
pub const SYSTEM_YEAR: u32 = 77;
/// System variable 78: the month, 1..=12 (`tm_mon + 1`).
pub const SYSTEM_MONTH: u32 = 78;
/// System variable 79: the day of the month, 1..=31 (`tm_mday`).
pub const SYSTEM_DAY: u32 = 79;
/// System variable 80: the hour, 0..=23 (`tm_hour`).
pub const SYSTEM_HOUR: u32 = 80;
/// System variable 81: the minute, 0..=59 (`tm_min`).
pub const SYSTEM_MINUTE: u32 = 81;
/// System variable 82: the second, 0..=59 (`tm_sec`).
pub const SYSTEM_SECOND: u32 = 82;
/// The date and time variables, year first ([`SYSTEM_YEAR`] to [`SYSTEM_SECOND`]).
pub const SYSTEM_DATE_TIME: std::ops::RangeInclusive<u32> = SYSTEM_YEAR..=SYSTEM_SECOND;

/// System variables events cannot write: the editor's `[RO]` entries that
/// Game.exe's setter has no case for (variable 20 "Choice Cursor
/// Position" maps to a case that only returns). Its switch covers
/// `0..=150` and drops everything above, so 155..=160 are read-only too.
/// Variable 84 ([`SYSTEM_TILE_SIZE_MODE`]) is a getter of the screen
/// resolution, so a save load must not bring back another mode. The date and time (77 to 82)
/// are the clock's, so a save load keeps the running ones.
pub const READ_ONLY_SYSTEM: [u32; 34] = [
    20, 24, 30, 31, 32, 39, 43, 44, 45, 46, 47, 77, 78, 79, 80, 81, 82, 84, 108, 111, 112, 114,
    115, 116, 117, 118, 119, 143, 155, 156, 157, 158, 159, 160,
];

/// True if events cannot write system variable `n`.
pub fn is_read_only_system(n: u32) -> bool {
    READ_ONLY_SYSTEM.contains(&n)
}

/// `Game.dat` words `1 + 2 * speed` / `2 + 2 * speed`: the hero's / the
/// map events' advance per frame (quarter pixels) at move speed `speed`.
const WORD_HERO_SPEED: usize = 1;
const WORD_EVENT_SPEED: usize = 2;

/// The speed table read from `words` from `first` on, every other word; a
/// missing or zero word keeps the standard doubling for its speed.
fn speed_table(words: &[u16], first: usize) -> [u16; 7] {
    let mut table = DEFAULT_SPEED_TABLE;
    for (slot, &advance) in table.iter_mut().zip(words.iter().skip(first).step_by(2)) {
        if advance > 0 {
            *slot = advance;
        }
    }
    table
}

/// `Game.dat` word holding the adjusted version (sys 114).
const WORD_ADJUSTED_VERSION: usize = 15;
/// `Game.dat` word holding the version of the editor that last saved the file
/// (Game.exe 3.691 starts it at its own [`GAME_EXE_VERSION`] and a file shorter than 19 words
/// leaves it there).
const WORD_SAVED_EDITOR_VERSION: usize = 18;
/// A pinned version of at least this (3.40) gives way to a saving editor above it.
const SAVED_VERSION_OVERRIDE_FLOOR: i32 = 340;
/// The version a pinned (not "Latest") word resolves to: Game.exe takes the saving editor's
/// over one of 3.40 or more.
const fn pinned_version(pinned: i32, saved_by: i32) -> i32 {
    if pinned >= SAVED_VERSION_OVERRIDE_FLOOR && saved_by > SAVED_VERSION_OVERRIDE_FLOOR {
        saved_by
    } else {
        pinned
    }
}
/// The profile of `game`, whose word 15 is `raw_adjusted_version` and resolves to
/// `adjusted_version`. A "Latest" word an executable before 3.30 leaves alone resolves to
/// 3.29, past [`TOUCH_ON_REFUSED_STEP_VERSION`] even when the build that runs the data is
/// older than that gate: the saving editor stands for the executable.
fn game_compat(
    game: &WolfGameDat,
    adjusted_version: i32,
    raw_adjusted_version: i32,
) -> CompatProfile {
    let mut compat = CompatProfile::from_adjusted_version(adjusted_version, game.footer_byte);
    compat.touch_checks_every_step |= raw_adjusted_version >= LATEST_ADJUSTED_VERSION
        && game.footer_byte < V230_GAME_DAT_FOOTER
        && game
            .words
            .get(WORD_SAVED_EDITOR_VERSION)
            .is_some_and(|&saved| (1..TOUCH_ON_REFUSED_STEP_VERSION).contains(&i32::from(saved)));
    compat
}

/// `Game.dat` words holding the screen width and height (sys 116, 117).
const WORD_SCREEN_WIDTH: usize = 16;
const WORD_SCREEN_HEIGHT: usize = 17;
/// `Game.dat` settings byte holding the tile size (sys 118).
const SETTING_TILE_SIZE: usize = 0;
/// `Game.dat` settings byte holding the movement unit (sys 156; editor
/// "Default Character Movement Unit": 0 "0.5 Tile", 1 "1 Tile").
const SETTING_MOVEMENT_UNIT: usize = 8;
/// `Game.dat` settings byte holding the default hitbox (editor "Default
/// Hitbox": 0 "1x0.5 Tile", 1 "1x1 Tile"); the hero's is
/// `byte == 1`.
const SETTING_DEFAULT_HITBOX: usize = 9;
/// `Game.dat` settings byte holding "Character Sprite Direction" (8:
/// "8-Directional", read by the character constructor).
const SETTING_SPRITE_DIRECTIONS: usize = 1;
/// `Game.dat` settings byte holding the patterns per facing of the character
/// sheets (5: 5-pattern sheets, any other value: the standard 3).
const SETTING_PATTERN_COUNT: usize = 7;
/// `Game.dat` settings byte holding "Character Movement Direction" (4 or 8;
/// read by random moves and faces).
const SETTING_MOVE_DIRECTIONS: usize = 2;
/// Game.dat settings byte 39, read by command 140: when
/// 1, a sound's volume of 0 plays at 100 %.
const SETTING_ZERO_VOLUME_IS_FULL: usize = 39;
/// Game.dat settings byte 5, read by the character
/// graphics: when 1, characters cast shadows
const SETTING_SHADOWS: usize = 5;
/// `Game.dat` settings byte 18, the picture draw method: 1 draws scaled pictures and the zoomed
/// map with bilinear filtering (`DX_DRAWMODE_BILINEAR`); any other value, or a byte the settings
/// stop short of, is nearest pixel. Confirmed on 3.691 and 3.736; older eras unverified.
const SETTING_PICTURE_DRAW_MODE: usize = 18;
/// `Game.dat` settings byte holding "Choice Separation" (sys 159): the gap
/// between the choice window's rows. The Sample Game's
/// is 5.
const SETTING_CHOICE_SEPARATION: usize = 12;
/// `Game.dat` settings byte holding "Letter Spacing" (sys 157): a signed amount every
/// character's advance is reduced by, in units of half the draw multiplier.
const SETTING_LETTER_SPACING: usize = 10;
/// `Game.dat` settings byte holding "Line Spacing" (sys 158): the pixels
/// (in units of half the draw multiplier) a line break adds under message
/// text.
const SETTING_LINE_SPACING: usize = 11;
/// The adjusted version from which the line spacing is read even from a
/// settings vector too short to hold its byte (v3.x).
const LINE_SPACING_VERSION: i32 = 300;
/// The length of the settings vector that has byte 35, the one the window
/// defaults and the choice window's placement read. The v2 game's
/// vector (0x15 bytes) and
/// v2.24's (0x16) lack it.
const WINDOW_BRANCH_SETTINGS_LEN: usize = 36;
/// `Game.dat` settings byte 35: 1 lays the windows out from the screen size. A
/// stored 0 selects the tile branch ([`SystemInfo::legacy_windows`]): the tile
/// relative windows, line spacing and picture order.
const SETTING_SCREEN_RELATIVE_WINDOWS: usize = 35;
/// `Game.dat` settings byte 14: the font mode (read by the font
/// manager's init; the editor's "Font Type" / "Retro Mode").
const SETTING_FONT_MODE: usize = 14;
/// The language the runtime's UI font table is picked by (`Game.dat` settings byte 17, read
/// as a signed byte modulo 100).
const SETTING_FONT_LANGUAGE: usize = 17;
/// System variable 156 "Character Movement Unit".
const SYSTEM_MOVEMENT_UNIT: u32 = 156;
/// System variable 155, "[RO] Character Movement Direction (4/8)": the
/// `Game.dat` settings byte 2 ([`SETTING_MOVE_DIRECTIONS`]).
const SYSTEM_MOVE_DIRECTIONS: u32 = 155;
/// System variables 71 and 72, "Mouse X / Y", in pixels of the
/// game's screen; the runner refreshes them every tick.
pub const SYSTEM_MOUSE_X: u32 = 71;
/// System variable 72, the mouse Y in pixels of the game's screen.
pub const SYSTEM_MOUSE_Y: u32 = 72;
/// System variable 76, the mouse wheel: the notches turned since it was last
/// read (positive: away from the player, up), which a read takes back to 0. The
/// host adds them as they come ([`crate::VariableStore::add_mouse_wheel`]).
/// The manual does not list it; the sign is the Win32 wheel's.
pub const SYSTEM_MOUSE_WHEEL: u32 = 76;
/// System variable 163 "touch-to-mouse conversion (1=ON, for touch devices)",
/// 1 at boot: with 1 a tap is a left click and a held touch a right click,
/// cancelled once the touch moves away; with 0 a touch is left to the device.
pub const SYSTEM_TOUCH_TO_MOUSE: u32 = 163;
/// System string 60 "`P` title bar override": when not empty, the window's
/// title, with `<TITLE>`, `<TITLE_PLUS>` and `<SOFT>` replaced
/// ([`title_bar`]).
pub const SYSTEM_STRING_TITLE_BAR: u32 = 60;

/// First of the system strings that replace the game's fonts while it runs, from build 3.693
/// on: `62` the primary font (slot 0), `63..=65` the sub-fonts of `\font[1]` to `\font[3]`.
pub const SYSTEM_STRING_FIRST_FONT_SLOT: u32 = 62;

/// The system string that replaces the default UI font, which the key input box draws in.
pub const SYSTEM_STRING_DEFAULT_UI_FONT: u32 = 67;

/// The system strings that replace fonts, in the order of the places they replace: the font
/// slots 0 to 3, then the default UI font.
pub const FONT_SYSTEM_STRINGS: [u32; 5] = [
    SYSTEM_STRING_FIRST_FONT_SLOT,
    SYSTEM_STRING_FIRST_FONT_SLOT + 1,
    SYSTEM_STRING_FIRST_FONT_SLOT + 2,
    SYSTEM_STRING_FIRST_FONT_SLOT + 3,
    SYSTEM_STRING_DEFAULT_UI_FONT,
];

/// System strings 40..49 "`RO` Choice 1..10": the expanded text of the options of the
/// last choice window opened, formatting codes (`\img[..]`) kept, cleared when the next one opens.
/// Ring-command games draw their options from them.
pub const SYSTEM_STRING_FIRST_CHOICE: u32 = 40;
/// How many choice system strings there are.
pub const SYSTEM_STRING_CHOICE_COUNT: u32 = 10;

/// What `<SOFT>` stands for in software mode, where it marks the title bar.
const SOFTWARE_MODE_TAG: &str = "【ソフトウェア】";

/// The title bar `template` (system string 60) gives: `<TITLE>` is the game's
/// main title, `<TITLE_PLUS>` its additional title, and `<SOFT>` the
/// software-mode mark when `software` and nothing otherwise. The tags are
/// replaced once, left to right, so a title that holds a tag is not expanded
/// again.
pub fn title_bar(template: &str, title: &str, title_plus: &str, software: bool) -> String {
    let mut shown = String::with_capacity(
        template
            .len()
            .saturating_add(title.len())
            .saturating_add(title_plus.len()),
    );
    let mut rest = template;
    while let Some(open) = rest.find('<') {
        shown.push_str(&rest[..open]);
        rest = &rest[open..];
        let tags = [
            ("<TITLE_PLUS>", title_plus),
            ("<TITLE>", title),
            ("<SOFT>", if software { SOFTWARE_MODE_TAG } else { "" }),
        ];
        match tags.iter().find(|(tag, _)| rest.starts_with(tag)) {
            Some((tag, text)) => {
                shown.push_str(text);
                rest = &rest[tag.len()..];
            }
            None => {
                shown.push('<');
                rest = &rest[1..];
            }
        }
    }
    shown.push_str(rest);
    shown
}

/// System variable 73 "Allow Mouse on Message/Choice? (1:ON)" (0 at boot,
/// writable): with 1 the message and choice windows read the mouse.
pub const SYSTEM_ALLOW_MOUSE_ON_WINDOWS: u32 = 73;
/// System variable 157 "Letter Spacing".
pub const SYSTEM_LETTER_SPACING: u32 = 157;
/// System variable 158 "Line Spacing".
pub const SYSTEM_LINE_SPACING: u32 = 158;
/// System variable 119 "Screen Resolution Multiplier" (1 or 2).
pub const SYSTEM_RESOLUTION_MULTIPLIER: u32 = 119;
/// System variable 159 "Choice Separation".
pub const SYSTEM_CHOICE_SEPARATION: u32 = 159;
/// Choice separation before `Game.dat` is read: the initialiser's
/// byte 12.
const DEFAULT_CHOICE_SEPARATION: i32 = 6;
/// Line spacing before `Game.dat` is read: the initialiser's byte 11.
/// The file's vector overrides it, a vector shorter than 13
/// bytes keeps it.
pub const DEFAULT_LINE_SPACING_UNITS: i32 = 6;
/// Game.dat settings byte 14: the default font types of text, whether they
/// are smoothed, and the text scale.
///
/// | Byte | Font types (plain / outlined) | Smoothed | Text scale |
/// |---|---|---|---|
/// | 0 | `0x22` / `0x23` (8x8 antialiased) | yes | 100 |
/// | 1 | `0` / `1` (1-bit) | no | 100 |
/// | 2 | `0` / `1` (1-bit) | no | 200 |
///
/// A `\A+` or `\A-` in a string overrides the smoothing. A value above 2 is
/// not seen in any target and reads as smooth.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FontMode {
    /// Smooth text at the presentation resolution (Sample, v3, the v2 game).
    #[default]
    Smooth,
    /// 1-bit text at the presentation resolution.
    OneBit,
    /// Retro: 1-bit text laid out at half scale and doubled (the UTF-8 3.x game).
    Retro,
}

impl FontMode {
    /// The mode settings byte 14 gives.
    pub fn from_settings_byte(byte: u8) -> Self {
        match byte {
            1 => Self::OneBit,
            2 => Self::Retro,
            _ => Self::Smooth,
        }
    }

    /// Whether text is smoothed unless a string says `\A-`.
    pub fn is_smooth(self) -> bool {
        self == Self::Smooth
    }
}

/// The draw multiplier `e0` of a window drawn `scale`
/// times larger than the frame the text is laid out on: `2 * scale`. In retro
/// font mode the text
/// is laid out on the logical frame, whose `scale` is 1.
pub fn draw_multiplier(scale: i32) -> i32 {
    scale.saturating_mul(2)
}

/// How far a line break moves the pen past the line height, in pixels for
/// a spacing of `units` (the `Game.dat` byte or a `\space` override) at
/// draw multiplier `e0`: `trunc(e0 * units / 2)`.
pub fn spacing_pixels(units: i32, e0: i32) -> i32 {
    units.saturating_mul(e0) / 2
}

/// `trunc(units * min(tile, 32) / 32)`: a spacing scaled by the tile size, as
/// the legacy branch of the line break does.
fn tile_scaled(units: i32, tile: i32) -> i32 {
    units.saturating_mul(tile.min(LEGACY_TILE_CAP)) / LEGACY_TILE_CAP
}

/// The tile size the legacy line spacing scales by at most.
const LEGACY_TILE_CAP: i32 = 32;

/// The largest game drawn enlarged: `Game.exe` blits a scene of up to 320 x
/// 240 2x to its 640 x 480 back buffer, where the host's
/// `use_high_res_ui` draws it likewise.
const ENLARGED_SCREEN_WIDTH: i32 = 320;
const ENLARGED_SCREEN_HEIGHT: i32 = 240;
/// The scale such a game's world is drawn at (tiles of 16 px at 2x).
const ENLARGED_DRAW_MULTIPLIER: i64 = 2;
/// The legacy window branch's margin and choice center height before the
/// division by the draw multiplier.
const LEGACY_WINDOW_MARGIN: i64 = 14;
const LEGACY_CHOICE_CENTER_Y: i64 = 170;

/// Where the gap between text lines comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LineSpacing {
    /// The engine's constant of 2 per unit of scale: a `Game.dat` settings
    /// vector too short to hold the line spacing byte.
    #[default]
    Fixed,
    /// Read from the variables as the confirmed `Game.exe` does: in one of two
    /// branches, which the target's `legacy_windows` flag picks.
    GameDat {
        /// Settings byte 0, the tile size, which the legacy branch scales
        /// the spacing by (capped at 32).
        tile: i32,
        /// The legacy branch (the UTF-8 3.x game): the spacing scaled by the tile
        /// size. Else the screen branch (Sample, v3): the spacing as is.
        legacy: bool,
    },
}

impl LineSpacing {
    /// The rule `settings` (a `Game.dat` settings vector) gives, in the
    /// screen branch ([`Self::with_legacy`] switches): any vector that has
    /// the line spacing byte is read, the v2.x ones included; one without
    /// it keeps [`Self::Fixed`].
    pub fn from_settings(settings: &[u8]) -> Self {
        Self::from_settings_for_version(settings, 0)
    }

    /// [`Self::from_settings`] for a game of `adjusted_version`: a v3.x game
    /// (`>= LINE_SPACING_VERSION`) reads the rule even from a settings vector
    /// too short to hold the line spacing byte; an older game keeps
    /// [`Self::Fixed`] then.
    pub fn from_settings_for_version(settings: &[u8], adjusted_version: i32) -> Self {
        if settings.len() <= SETTING_LINE_SPACING && adjusted_version < LINE_SPACING_VERSION {
            return Self::Fixed;
        }
        let tile = settings.get(SETTING_TILE_SIZE).copied().unwrap_or(0);
        Self::GameDat {
            tile: i32::from(tile.cast_signed()),
            legacy: false,
        }
    }

    /// The rule in the legacy branch when `legacy`, else the screen branch.
    /// [`Self::Fixed`] stays as it is.
    #[must_use]
    pub fn with_legacy(self, legacy: bool) -> Self {
        match self {
            Self::Fixed => Self::Fixed,
            Self::GameDat { tile, .. } => Self::GameDat { tile, legacy },
        }
    }

    /// The spacing of message text, in units: `variable` (system variable
    /// 158), or `fixed` (the engine's constant) under [`Self::Fixed`].
    pub fn message_units(self, fixed: i32, variable: i32) -> i32 {
        match self {
            Self::Fixed => fixed,
            Self::GameDat { .. } => variable,
        }
    }

    /// The pixels a spacing of `units` (system variable 158 or 159) adds at
    /// `scale`, the scale of the frame the text is laid out on.
    ///
    /// Screen branch: `trunc(e0 * units / 2)`. Legacy branch: `units' =
    /// trunc(units * min(tile, 32) / 32)`, then `trunc(e0 * units' / 2)`.
    pub fn pixels(self, units: i32, scale: i32) -> i32 {
        match self {
            Self::Fixed => units.saturating_mul(scale),
            Self::GameDat { legacy: false, .. } => spacing_pixels(units, draw_multiplier(scale)),
            Self::GameDat { tile, legacy: true } => {
                spacing_pixels(tile_scaled(units, tile), draw_multiplier(scale))
            }
        }
    }

    /// The pixels a choice window's row separation of `units` (system
    /// variable 159) adds at `scale`. A window sized from the tile size
    /// (`legacy_tile`) scales the separation by it before anything else even
    /// under [`Self::Fixed`] (confirmed in a v2.01 executable: 9 at tile 16 is
    /// 4); the other rules are [`Self::pixels`].
    pub fn choice_pixels(self, units: i32, scale: i32, legacy_tile: Option<i32>) -> i32 {
        match (self, legacy_tile) {
            (Self::Fixed, Some(tile)) => tile_scaled(units, tile).saturating_mul(scale),
            _ => self.pixels(units, scale),
        }
    }

    /// [`Self::pixels`] for a `\space` override, whose legacy order is
    /// `trunc(e0 * override / 2)` first and the tile scaling after.
    pub fn override_pixels(self, units: i32, scale: i32) -> i32 {
        match self {
            Self::GameDat { tile, legacy: true } => {
                tile_scaled(spacing_pixels(units, draw_multiplier(scale)), tile)
            }
            _ => self.pixels(units, scale),
        }
    }
}

/// Game.exe's frames a second from which the frame step is 1.
const BASE_FPS: i32 = 60;

/// System variables 1 / 2 "Message Window X / Y" and 3 / 4 "Choice Window
/// X / Y"; -1 places the window by itself.
pub const SYSTEM_MESSAGE_WINDOW_X: u32 = 1;
/// System variable 2, the message window's Y.
pub const SYSTEM_MESSAGE_WINDOW_Y: u32 = 2;
/// System variable 3, the choice window's X.
pub const SYSTEM_CHOICE_WINDOW_X: u32 = 3;
/// System variable 4, the choice window's Y.
pub const SYSTEM_CHOICE_WINDOW_Y: u32 = 4;
/// System variables 5 / 6 "Message Continue Icon X / Y" (the editor adds
/// "Add to Sys1 / Sys2"; the icon's draw reads Sys 5 alone and
/// adds Sys 6 to Sys 2).
pub const SYSTEM_CONTINUE_ICON_X: u32 = 5;
/// System variable 6, the message continue icon's Y offset.
pub const SYSTEM_CONTINUE_ICON_Y: u32 = 6;
/// System variable 14 "Show Choice Window? (1: ON)".
pub const SYSTEM_SHOW_CHOICE_WINDOW: u32 = 14;
/// System variable 8 "Base Font Size": the size message and choice windows
/// start their text at.
pub const SYSTEM_BASE_FONT_SIZE: u32 = 8;

/// System variable 40, where Game.exe draws the typed text of a keyboard input (command 122
/// source 3): its left edge, in logical pixels. Events write it.
pub const SYSTEM_KEYBOARD_INPUT_X: u32 = 40;
/// System variable 41, the top edge of the keyboard input text; see [`SYSTEM_KEYBOARD_INPUT_X`].
pub const SYSTEM_KEYBOARD_INPUT_Y: u32 = 41;
/// System variables 15 / 16 "Direction Key Repeat First / Next Wait
/// (frames)" (setters
/// keep them at 1 or more), read by the key repeat of `Input::update`.
pub const SYSTEM_KEY_REPEAT_FIRST: u32 = 15;
/// System variable 16, the direction key repeat's next wait in frames.
pub const SYSTEM_KEY_REPEAT_NEXT: u32 = 16;
/// System variables 15 / 16 before any event sets them.
pub const DEFAULT_KEY_REPEAT_FIRST: i32 = 16;
/// The default of [`SYSTEM_KEY_REPEAT_NEXT`], in frames.
pub const DEFAULT_KEY_REPEAT_NEXT: i32 = 5;
/// System variable 7 "Initial Choice": the row the next choice window's
/// cursor opens on, taken and reset to 0 each time one opens.
pub const SYSTEM_INITIAL_CHOICE: u32 = 7;
/// System variables 17 / 18 / 19 "Choice Confirm / Cursor / Cancel SE
/// (`SysDB` 3)" (setters
/// stored as given): the rows of the
/// sound effect list the choice window plays; a
/// negative row plays nothing.
pub const SYSTEM_CHOICE_CONFIRM_SE: u32 = 17;
/// System variable 20 "Choice Cursor Position (0, 1, 2.. N/A: -1)":
/// the open choice window's cursor row, written every frame
/// and -1 when no window is open (boot default).
pub const SYSTEM_CHOICE_CURSOR: u32 = 20;
/// System variable 20 without a choice window.
pub const NO_CHOICE_CURSOR: i32 = -1;
/// System variable 18, the choice cursor sound effect row.
pub const SYSTEM_CHOICE_CURSOR_SE: u32 = 18;
/// System variable 19, the choice cancel sound effect row.
pub const SYSTEM_CHOICE_CANCEL_SE: u32 = 19;
/// System variables 17..=19 before any event sets them.
pub const DEFAULT_CHOICE_SE: i32 = -1;
/// The adjusted version from which the choice window reads command 126's
/// "Key Input" table (`0x16b`). Below it every
/// key moves and answers the window.
pub const CHOICE_KEY_INPUT_VERSION: i32 = 363;
/// `Game.dat` word 15 (`adjusted_version`) for "Latest": every historical
/// version gate is open.
pub const LATEST_ADJUSTED_VERSION: i32 = 10_000;
/// Ver 3.730: `FIND_PATH_DIR` without a loop key follows the map's loop
/// (below, it never loops).
pub const FIND_PATH_LOOP_VERSION: i32 = 373;
/// Ver 3.692: command 173 stops the erased event's movement route (below,
/// the route plays on).
pub const ERASE_HALTS_ROUTE_VERSION: i32 = 369;
/// System variables 59 / 60 "Repeat Confirm / Cancel Key? (1:ON)"
/// (0 at boot), read by command 123's waits.
pub const SYSTEM_REPEAT_CONFIRM: u32 = 59;
/// System variable 60, whether the cancel key repeats (1: on).
pub const SYSTEM_REPEAT_CANCEL: u32 = 60;
/// 9 "Message Speed (X chars/s)": what the message window's typewriter
/// adds per frame, over 30.
pub const SYSTEM_MESSAGE_SPEED: u32 = 9;
/// 10 "Message Wait": the frames the message window waits after it opens before it types
/// ([`crate::message::Typewriter::open_delay`]).
pub const SYSTEM_MESSAGE_WAIT: u32 = 10;
/// System variable 9's value before any event sets it.
pub const DEFAULT_MESSAGE_SPEED: i32 = 120;
/// System variable 10's value at boot in a 3.x game: the message window waits one frame after
/// it opens before it types. Verified at boot on four 3.x builds (3.396, 3.599, 3.691, 3.739).
pub const DEFAULT_MESSAGE_WAIT: i32 = 1;
/// The lowest adjusted version whose boot gives system variable 10 [`DEFAULT_MESSAGE_WAIT`];
/// data of an editor before 3.00 keeps 0 there (2.x builds were not checked).
pub const MESSAGE_WAIT_DEFAULT_VERSION: i32 = 300;
/// 11 "Picture Text Display Speed (X chars/s)": the typewriter speed a text
/// picture captures when it is shown ([`crate::picture::Pictures::set_text_typewriter`]).
pub const SYSTEM_PICTURE_TEXT_SPEED: u32 = 11;
/// System variable 11's value at boot: fast enough to show every text picture at once.
pub const DEFAULT_PICTURE_TEXT_SPEED: i32 = 1_000_000;
/// System variable 36, the hero's shadow graphic: the same 16-bit field as the character
/// variable `V[9180005]`, 0 at boot. The shadow number drawn is its low byte
/// ([`crate::NO_SHADOW`] draws none).
pub const SYSTEM_HERO_SHADOW: u32 = 36;
/// System variable 37 "Distance Between Members (Steps)": the hero steps between one party
/// member and the next. Read as a 16-bit word, clamped to at least 1.
pub const SYSTEM_FOLLOWER_SPACING: u32 = 37;
/// System variable 37's value at boot (Game.exe 2.x and 3.x alike).
pub const DEFAULT_FOLLOWER_SPACING: i32 = 2;
/// System variable 23 "Ruby Font Size" (setter,
/// negatives stored as 0): the rubies' size before any `\fR`, taken as a
/// message window or text opens. Game.exe writes it only through the setter, so
/// it is 0 until an event sets it.
pub const SYSTEM_RUBY_FONT_SIZE: u32 = 23;
/// System variables 26 / 27 "Choice Window X / Y Margin" (setters from
/// version 2.30). The
/// brief's "Sys 25 / Sys 26" are one off: 25 is "Current Save".
pub const SYSTEM_CHOICE_MARGIN_X: u32 = 26;
/// System variable 27, the choice window's Y margin.
pub const SYSTEM_CHOICE_MARGIN_Y: u32 = 27;
/// The adjusted version from which the choice window has margins (`0xe6`).
pub const CHOICE_MARGIN_VERSION: i32 = 230;
/// Choice margins below [`CHOICE_MARGIN_VERSION`].
const NO_CHOICE_MARGIN: i32 = -999;

/// The `Game.dat` footer byte of WOLF RPG Editor 2.0x data (`0xC3` is 2.1x,
/// `0xC4` 2.20 and later).
pub const V2_GAME_DAT_FOOTER: u8 = 0xC2;

/// The `Game.dat` footer byte of data the editor saved from version 3.30 on (3.06 data carries
/// `0xC3`). Game.exe 3.691 only validates the footer (`0xC2..=0xC4` load, `0xC5` does not);
/// the "Latest" adjusted version does not depend on it (see [`SystemInfo::from_game_dat`]).
pub const V230_GAME_DAT_FOOTER: u8 = 0xC4;

/// The adjusted version (`0xE5`) Game.exe substitutes for a "Latest"
/// ([`LATEST_ADJUSTED_VERSION`]) word when the `Game.dat` header's text-mode byte (byte 9) is
/// not `'U'` (UTF-8), that is, for data a 2.x editor wrote.
pub const PRE_V230_ADJUSTED_VERSION: i32 = 229;

/// The adjusted version the engine gives UTF-8 "Latest" data whose footer is below
/// [`V230_GAME_DAT_FOOTER`] (`0xC2`/`0xC3`: saved by an editor before 3.30). The `Game.exe` builds
/// of that time (3.06, 3.17, 3.19 and one more, read statically) only normalize non-UTF-8 data, so
/// the word stays "Latest" there and every gate the build knows is open, none of the 3.30 and later
/// ones. 329 is the largest value below every gate of [`crate::CompatProfile`] above 3.29. The
/// footer standing for the shipped executable's era is an assumption, not a confirmed fact. Such data whose
/// saving editor (`words[18]`) is 3.30 or later (only 3.30 to 3.303 write footer 0xC3 then) reads
/// that editor's version instead.
pub const PRE_V330_LATEST_VERSION: i32 = 329;

/// The editor version (x100) from which system variable 114 exists: `Game.exe` builds before
/// Ver 3.50 return 0 for it, whatever `Game.dat` holds. Confirmed statically on 3.05, 3.06, 3.113,
/// 3.17 to 3.20 and 3.303 to 3.396; the first build that returns the word is by 3.599.
pub const SYSTEM_114_FIRST_VERSION: i32 = 350;

/// The lowest adjusted version Game.exe gives UTF-8 "Latest" data: a file saved by an editor
/// older than 3.30 reads as 3.30.
pub const UTF8_LATEST_FLOOR_VERSION: i32 = 330;

/// The values behind system variables 111..=119.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemInfo {
    /// 111: the game window has the focus.
    pub window_active: bool,
    /// 112: started from the editor's test play.
    pub test_play: bool,
    /// 114: the version the game data asks Game.exe to behave as (x100).
    pub adjusted_version: i32,
    /// 114 returns [`Self::adjusted_version`]; false for data saved by an editor before
    /// [`SYSTEM_114_FIRST_VERSION`], whose executable has no such variable and reads 0. The
    /// resolved version still drives every gate ([`Self::compat`]).
    pub adjusted_version_readable: bool,
    /// 115: [`GAME_EXE_VERSION`], or the version a game built for one
    /// editor version (300 up to "Latest") asks for, which it checks.
    pub game_exe_version: i32,
    /// 116: the game's screen width in pixels.
    pub screen_width: i32,
    /// 117: the game's screen height in pixels.
    pub screen_height: i32,
    /// 118: the tile size in pixels.
    pub tile_size: i32,
    /// 119: how many times larger Game.exe draws the screen.
    pub resolution_multiplier: i32,
    /// 156: the characters' movement unit, 0 (half a tile) or 1 (a tile).
    pub movement_unit: i32,
    /// Advance per frame in quarter pixels by move speed `0..=6` for the
    /// hero (`Game.dat` words `1 + 2 * speed`; not a system variable).
    pub hero_speed_table: [u16; 7],
    /// The same for map events (`Game.dat` words `2 + 2 * speed`).
    pub event_speed_table: [u16; 7],
    /// 157: the default letter spacing of text, in units of half the draw multiplier
    /// (`Game.dat` settings byte 10).
    pub letter_spacing: i32,
    /// 158: the line spacing of message text, in units of half the draw
    /// multiplier (`Game.dat` settings byte 11).
    pub message_spacing: i32,
    /// 159: the pixels between the choice window's rows.
    pub choice_separation: i32,
    /// The hero's "1x1 Hitbox" (not a system variable): it widens the
    /// trigger checks by half a tile ([`crate::contact`]).
    pub hero_full_hitbox: bool,
    /// Diagonal sprites and movement directions (not system variables),
    /// for the characters' routes ([`crate::actor`]).
    pub character_settings: CharacterSettings,
    /// Game.dat settings byte 39 is 1: command 140 plays a volume of 0 at
    /// 100 % (not a system variable).
    pub zero_volume_is_full: bool,
    /// Game.dat settings byte 5 is 1: characters cast the shadows of
    /// `SysDataBase` type 9 (not a system variable).
    pub shadows: bool,
    /// Game.dat settings byte 18 is 1: stretched pictures and the zoomed map are filtered
    /// bilinearly instead of nearest pixel (not a system variable).
    pub picture_bilinear: bool,
    /// The choice window is the one of data below version 2.30: sized from the
    /// tile size, no margins (not a system variable). The gate is the
    /// `Game.dat` footer byte `0xC2` (2.0x data) or an adjusted version below
    /// 2.30, which is the word Game.exe compares.
    pub legacy_choice_window: bool,
    /// The editor-era capability table derived from [`Self::adjusted_version`] and the
    /// `Game.dat` footer byte: the single place the version gates are decided
    /// ([`CompatProfile`]). Set by [`Self::from_game_dat`]; the subsystems read it, not the
    /// number.
    pub compat: CompatProfile,
    /// The target runs the confirmed executable's legacy window branch (what
    /// its runtime settings cell 35 selects, read by the
    /// window defaults and the choice window's placement):
    /// the defaults from the tile size, not the screen
    /// size, and the line spacing scaled by the tile. True if `Game.dat`'s
    /// settings byte 35 is stored as 0 ([`Self::from_game_dat`]); the host adds
    /// the targets measured on the tile branch although their file does not say
    /// so (the UTF-8 3.x game's byte 35 is 1 and its runtime cell 0) through
    /// [`Self::with_legacy_windows`]. The executable's own initial value is the
    /// screen branch. Not a system variable.
    pub legacy_windows: bool,
    /// `Game.dat`'s settings vector is shorter than
    /// `WINDOW_BRANCH_SETTINGS_LEN`: the v2 game's and v2.24's, whose
    /// executables are unconfirmed (see [`Self::windows_use_tile_branch`]). False
    /// without a `Game.dat`. Not a system variable.
    pub short_settings: bool,
    /// Where the gap between text lines comes from (not a system variable).
    pub line_spacing: LineSpacing,
    /// The encoding of the game's text (Game.dat's mode byte, not a system
    /// variable), whose bytes the message typewriter counts.
    pub text_encoding: WolfEncoding,
    /// The version magic the game's `Game.exe` writes into its saves, by the
    /// length of `Game.dat`'s settings ([`crate::save::NATIVE_MAGICS`]), or
    /// deduced for a length outside the table ([`deduce_native_save_magic`]).
    /// `Some` for every parsed `Game.dat`; `None` only without one.
    pub native_save_magic: Option<u16>,
    /// The version magic the game's `Game.exe` writes
    /// ([`crate::save::executable_save_magic`]); `None` when the front end
    /// found no version of it. `Game.dat` does not say: whoever opens the
    /// game sets it.
    pub executable_save_magic: Option<u16>,
    /// The last byte of `Game.dat` (its era marker), as read; 0 without a `Game.dat`. Kept for
    /// the diagnostics, which show what the era gates were derived from.
    pub footer_byte: u8,
    /// Game.dat settings byte 14 (not a system variable): the font types
    /// text starts with and the text scale ([`FontMode`]).
    pub font_mode: FontMode,
    /// Game.exe's frame step (not a system variable): the
    /// frames of a 60 frames a second game one frame stands for
    /// ([`frame_step`]).
    pub frame_step: u32,
}

/// The frame step of a game running `fps` frames a second (Game.dat
/// settings byte 4), as Game.exe computes it once at boot:
/// `60 / fps`, the byte read as an `i8` and taken as 1
/// below 1. The Sample Game's 60 gives 1, 30 gives 2, 15 gives 4.
///
/// Above 60 Game.exe's step is 0, which stops its waits and divides by
/// zero in the key repeat; the engine keeps the step at 1 or
/// more.
pub fn frame_step(fps: u8) -> u32 {
    let fps = i32::from(fps.cast_signed());
    // The divisor is at least 1.
    let step = BASE_FPS.checked_div(fps.max(1)).unwrap_or(1);
    u32::try_from(step).unwrap_or(1).max(1)
}

impl Default for SystemInfo {
    /// Game.exe's values before `Game.dat` is read:
    /// adjusted version 10000, 640 x 480, tile size 32,
    /// multiplier 1, settings bytes 8 and 9 zero.
    /// A running game's window is active, and it is not a
    /// test play.
    fn default() -> Self {
        Self {
            window_active: true,
            test_play: false,
            adjusted_version: LATEST_ADJUSTED_VERSION,
            adjusted_version_readable: true,
            game_exe_version: GAME_EXE_VERSION,
            screen_width: 640,
            screen_height: 480,
            tile_size: 32,
            resolution_multiplier: 1,
            movement_unit: 0,
            hero_speed_table: DEFAULT_SPEED_TABLE,
            event_speed_table: DEFAULT_SPEED_TABLE,
            letter_spacing: 0,
            message_spacing: DEFAULT_LINE_SPACING_UNITS,
            choice_separation: DEFAULT_CHOICE_SEPARATION,
            hero_full_hitbox: false,
            // Provisional: Game.exe's values for settings bytes 1 and 2
            // before Game.dat is read are not confirmed.
            character_settings: CharacterSettings::default(),
            zero_volume_is_full: false,
            // Provisional: not confirmed before Game.dat is read.
            shadows: false,
            picture_bilinear: false,
            legacy_choice_window: false,
            compat: CompatProfile::latest(),
            legacy_windows: false,
            short_settings: false,
            line_spacing: LineSpacing::Fixed,
            text_encoding: WolfEncoding::ShiftJis,
            native_save_magic: None,
            executable_save_magic: None,
            footer_byte: 0,
            // The settings initialiser's value.
            font_mode: FontMode::Smooth,
            // Game.exe's frame step as its image's `.data` holds it.
            frame_step: 1,
        }
    }
}

/// The version magic a build writes into its saves, from what its
/// `Game.dat` shows.
///
/// A settings length in [`NATIVE_MAGICS`] gives its magic. Any other length
/// (a custom or unseen build) is deduced, so that no `Game.dat` leaves the
/// engine without a native save layout:
/// - the v2 footer byte ([`V2_GAME_DAT_FOOTER`]), a version below 220 or settings no longer
///   than v2.24's (`0x16`) is a v2 game: `0x7D`;
/// - UTF-8 text: `0x9B`;
/// - version 370 or later: `0xA0`;
/// - otherwise `0x9E`.
pub fn deduce_native_save_magic(
    settings_len: usize,
    footer_byte: u8,
    is_utf8: bool,
    adjusted_version: i32,
) -> u16 {
    if let Some(&(_, magic)) = NATIVE_MAGICS.iter().find(|&&(len, _)| len == settings_len) {
        return magic;
    }
    if footer_byte == V2_GAME_DAT_FOOTER || adjusted_version < 220 || settings_len <= 0x16 {
        0x7D
    } else if is_utf8 {
        0x9B
    } else if adjusted_version >= 370 {
        0xA0
    } else {
        0x9E
    }
}

impl SystemInfo {
    /// The values with [`Self::legacy_windows`] set, which the line spacing
    /// follows. It replaces what `Game.dat` selected: a caller adding a
    /// target's flag passes both, joined. A short settings vector
    /// ([`Self::short_settings`]) keeps the tile-scaled line spacing even when
    /// `legacy` is false, as [`Self::from_game_dat`] chose it.
    #[must_use]
    pub fn with_legacy_windows(mut self, legacy: bool) -> Self {
        self.legacy_windows = legacy;
        self.line_spacing = self.line_spacing.with_legacy(legacy || self.short_settings);
        self
    }

    /// True if the window defaults and the choice center take the tile
    /// branch ([`Self::window_defaults`], [`Self::choice_center`]): the
    /// game or its target selects the legacy branch ([`Self::legacy_windows`]),
    /// or `Game.dat`'s settings vector has no byte 35 ([`Self::short_settings`]).
    ///
    /// The second case is the behaviour kept from before the branch followed
    /// the target: those games' executables (the v2 game, v2.24) are mostly
    /// unconfirmed, and with the file byte absent (not 1) their windows were
    /// always laid out from the tile size. A v2.01 executable of a 320 x 240
    /// game (confirmed) lays its choice window out from the tile size too. A game
    /// without a `Game.dat` keeps the screen branch, the executable's own
    /// initial cell.
    /// The line spacing follows the same condition ([`Self::line_spacing`]);
    /// only the picture order follows [`Self::legacy_windows`] alone.
    pub fn windows_use_tile_branch(&self) -> bool {
        self.legacy_windows || self.short_settings
    }

    /// What the tile branch divides its margin and choice center height by:
    /// [`Self::draw_multiplier`], for the confirmed legacy target and for a
    /// short settings vector alike. The v2.01 executable of a 320 x 240 game
    /// reads its draw scale (2) there, where variable 119 stays 1; a game
    /// larger than that draws at variable 119, which is what the v2 game's
    /// 640 x 480 screen divided by before.
    fn tile_branch_divisor(&self) -> i64 {
        self.draw_multiplier()
    }

    /// The scale the legacy window branch divides by at draw time: the one the
    /// engine draws the game's world at, 2 for a game of up to 320 x 240,
    /// else [`Self::resolution_multiplier`]. What sets the draw scale is not confirmed.
    pub fn draw_multiplier(&self) -> i64 {
        if self.screen_width <= ENLARGED_SCREEN_WIDTH
            && self.screen_height <= ENLARGED_SCREEN_HEIGHT
        {
            ENLARGED_DRAW_MULTIPLIER
        } else {
            i64::from(self.resolution_multiplier.max(1))
        }
    }

    /// How far the game's characters step: [`Self::movement_unit`] read
    /// as Game.exe reads settings byte 8 (`1 + (byte == 1)`).
    pub fn step_unit(&self) -> StepUnit {
        StepUnit::from_settings_byte(u8::try_from(self.movement_unit).unwrap_or(0))
    }

    /// The values `game` gives, defaults where it is too short.
    ///
    /// The multiplier stays 1: Game.exe sets 2 behind opaque predicates
    /// whose condition is not confirmed.
    pub fn from_game_dat(game: &WolfGameDat) -> Self {
        let defaults = Self::default();
        let word = |index: usize, default: i32| {
            game.words
                .get(index)
                .map_or(default, |&w| i32::from(w.cast_signed()))
        };
        let setting = |index: usize| game.settings_bytes.get(index).copied();
        // Without the resolution words (v2.0x) the parser's tile-size
        // derivation stands in.
        let resolution = |pixels: u32| i32::try_from(pixels).unwrap_or(i32::MAX);
        // A game built for one editor version (300..10_000) expects that
        // version in Sys[115]; "Latest" (10_000) expects Game.exe's own.
        // Game.exe 3.691 resolves a "Latest" word from the header's text-mode byte, never the
        // footer: a file that is not UTF-8 reads 229; a UTF-8 file reads the version of the
        // editor that saved it (at least 3.30). A word below "Latest" stands. Confirmed and probed
        // on 3.691 only. That is what a newer exe does with old data: executables before 3.30 leave
        // a UTF-8 "Latest" word alone, so data with a footer below 0xC4 gets the pre-3.30 value.
        let raw_adjusted_version = word(WORD_ADJUSTED_VERSION, defaults.adjusted_version);
        let adjusted_version = if raw_adjusted_version < LATEST_ADJUSTED_VERSION {
            pinned_version(raw_adjusted_version, word(WORD_SAVED_EDITOR_VERSION, 0))
        } else if game.is_utf8 && game.footer_byte < V230_GAME_DAT_FOOTER {
            // Footer 0xC3 spans editors 3.00 to 3.303; the 3.30x ones know the 330 gates and
            // still leave the word alone, so a saving editor of 3.30 or later stands as it is.
            let saved_by = word(WORD_SAVED_EDITOR_VERSION, 0);
            if saved_by >= UTF8_LATEST_FLOOR_VERSION {
                saved_by
            } else {
                PRE_V330_LATEST_VERSION
            }
        } else if game.is_utf8 {
            word(WORD_SAVED_EDITOR_VERSION, GAME_EXE_VERSION).max(UTF8_LATEST_FLOOR_VERSION)
        } else {
            PRE_V230_ADJUSTED_VERSION
        };
        // Sys[115] keeps following the raw word: the probe read word 15, not variable 115, so a
        // "Latest" file still reports Game.exe's own version there.
        let game_exe_version = if (300..defaults.adjusted_version).contains(&raw_adjusted_version) {
            raw_adjusted_version
        } else {
            defaults.game_exe_version
        };
        let font_language = setting(SETTING_FONT_LANGUAGE).map_or(DEFAULT_FONT_LANGUAGE, |b| {
            // A negative remainder names no table.
            u8::try_from(i32::from(b.cast_signed()) % 100).unwrap_or(u8::MAX)
        });
        let compat = game_compat(game, adjusted_version, raw_adjusted_version)
            .with_font_language(font_language);
        // The executable of data an editor before 3.50 saved has no variable 114 (it reads 0).
        // The saving editor stands for the shipped executable, as in the footer rules above; a
        // file too short to carry word 18 reads as the newest only with a 0xC4 footer.
        let saved_by_default = if game.footer_byte >= V230_GAME_DAT_FOOTER {
            GAME_EXE_VERSION
        } else {
            0
        };
        let adjusted_version_readable =
            word(WORD_SAVED_EDITOR_VERSION, saved_by_default) >= SYSTEM_114_FIRST_VERSION;
        // A settings vector that stops short of byte 35 is not a stored 0
        // ([`Self::short_settings`]).
        let legacy_windows = game.settings_bytes.get(SETTING_SCREEN_RELATIVE_WINDOWS) == Some(&0);
        let short_settings = game.settings_bytes.len() < WINDOW_BRANCH_SETTINGS_LEN;
        Self {
            adjusted_version,
            adjusted_version_readable,
            game_exe_version,
            screen_width: word(WORD_SCREEN_WIDTH, resolution(game.resolution_width)),
            screen_height: word(WORD_SCREEN_HEIGHT, resolution(game.resolution_height)),
            tile_size: setting(SETTING_TILE_SIZE)
                .map_or(defaults.tile_size, |b| i32::from(b.cast_signed())),
            movement_unit: setting(SETTING_MOVEMENT_UNIT)
                .map_or(defaults.movement_unit, |b| i32::from(b.cast_signed())),
            hero_speed_table: speed_table(&game.words, WORD_HERO_SPEED),
            event_speed_table: speed_table(&game.words, WORD_EVENT_SPEED),
            letter_spacing: setting(SETTING_LETTER_SPACING)
                .map_or(defaults.letter_spacing, |b| i32::from(b.cast_signed())),
            message_spacing: setting(SETTING_LINE_SPACING)
                .map_or(defaults.message_spacing, |b| i32::from(b.cast_signed())),
            choice_separation: setting(SETTING_CHOICE_SEPARATION)
                .map_or(defaults.choice_separation, |b| i32::from(b.cast_signed())),
            hero_full_hitbox: setting(SETTING_DEFAULT_HITBOX)
                .map_or(defaults.hero_full_hitbox, |b| b == 1),
            character_settings: CharacterSettings {
                diagonal_sprites: setting(SETTING_SPRITE_DIRECTIONS)
                    .map_or(defaults.character_settings.diagonal_sprites, |b| b == 8),
                directions: setting(SETTING_MOVE_DIRECTIONS)
                    .unwrap_or(defaults.character_settings.directions),
                pattern_count: setting(SETTING_PATTERN_COUNT).map_or(
                    defaults.character_settings.pattern_count,
                    crate::animation::normalize_pattern_count,
                ),
            },
            // Settings that stop short of byte 39 (v2.0x to v2.30) predate the switch, and those
            // games' volume 0 already plays at full.
            zero_volume_is_full: setting(SETTING_ZERO_VOLUME_IS_FULL).map_or(
                game.settings_bytes.len() <= SETTING_ZERO_VOLUME_IS_FULL,
                |b| b == 1,
            ),
            shadows: setting(SETTING_SHADOWS).map_or(defaults.shadows, |b| b == 1),
            picture_bilinear: setting(SETTING_PICTURE_DRAW_MODE).is_some_and(|b| b == 1),
            legacy_choice_window: compat.legacy_choice_window(),
            compat,
            legacy_windows,
            short_settings,
            line_spacing: LineSpacing::from_settings_for_version(
                &game.settings_bytes,
                adjusted_version,
            )
            .with_legacy(legacy_windows || short_settings),
            text_encoding: WolfEncoding::from_is_utf8(game.is_utf8),
            native_save_magic: Some(deduce_native_save_magic(
                game.settings_bytes.len(),
                game.footer_byte,
                game.is_utf8,
                adjusted_version,
            )),
            font_mode: setting(SETTING_FONT_MODE)
                .map_or(defaults.font_mode, FontMode::from_settings_byte),
            frame_step: frame_step(game.fps),
            footer_byte: game.footer_byte,
            ..defaults
        }
    }

    /// The value of system variable 114: the adjusted version, or 0 where the executable has no
    /// such variable ([`Self::adjusted_version_readable`]).
    pub fn sys_114(&self) -> i32 {
        if self.adjusted_version_readable {
            self.adjusted_version
        } else {
            0
        }
    }

    /// Ticks a step of `units` half tiles takes at `move_speed` for the
    /// hero (`is_hero`) or a map event: the distance (`tile_size * 2 * units`
    /// quarter pixels) over the speed table's advance per frame, rounded up (the last tick
    /// stops at the target), at least 1.
    pub fn step_duration(&self, is_hero: bool, move_speed: u8, units: i32) -> u8 {
        let table = if is_hero {
            &self.hero_speed_table
        } else {
            &self.event_speed_table
        };
        #[allow(
            clippy::indexing_slicing,
            reason = "the speed tables hold 7 entries and the index is at most 6"
        )]
        let advance = i32::from(table[usize::from(move_speed).min(6)].max(1));
        let distance = self
            .tile_size
            .saturating_mul(2)
            .saturating_mul(units.max(1));
        // `advance` is at least 1, and `distance` is positive.
        let ticks = distance
            .saturating_add(advance.saturating_sub(1))
            .checked_div(advance);
        u8::try_from(ticks.unwrap_or(1).max(1)).unwrap_or(u8::MAX)
    }

    /// What system variable 119 reads: 2 for a game of up to 320 x 240 and
    /// [`Self::resolution_multiplier`] for a larger one. Layout keeps dividing by
    /// [`Self::draw_multiplier`] and `resolution_multiplier`, not by this. Confirmed natively on
    /// v3.396, v3.599, v3.691 and v3.739 at 320 x 240; other eras unverified.
    fn sys_119(&self) -> i32 {
        if self.screen_width <= ENLARGED_SCREEN_WIDTH
            && self.screen_height <= ENLARGED_SCREEN_HEIGHT
        {
            2
        } else {
            self.resolution_multiplier
        }
    }

    /// What system variable 116 or 117 reads for the screen side `side`: the side, or 0 for
    /// data older than Ver 2.22 ([`CompatProfile::screen_size_sysvars_enabled`]).
    const fn screen_sysvar(&self, side: i32) -> i32 {
        if self.compat.screen_size_sysvars_enabled {
            side
        } else {
            0
        }
    }

    /// Writes the values into `vars`' system variables 111..=119 (113 is
    /// unused and reads 0; 116 / 117 read 0 before Ver 2.22 while
    /// [`VariableStore::screen`] keeps the real size), 155, 156, 158 and 159, then 84, the
    /// master volumes 100..=102, the key config 52..=57 and the scaling mode 140.
    pub fn apply(&self, vars: &mut VariableStore) {
        let values = [
            (SYSTEM_WINDOW_ACTIVE, i32::from(self.window_active)),
            (112, i32::from(self.test_play)),
            (114, self.sys_114()),
            (115, self.game_exe_version),
            (SYSTEM_SCREEN_WIDTH, self.screen_sysvar(self.screen_width)),
            (SYSTEM_SCREEN_HEIGHT, self.screen_sysvar(self.screen_height)),
            (SYSTEM_TILE_SIZE, self.tile_size),
            (SYSTEM_RESOLUTION_MULTIPLIER, self.sys_119()),
            (
                SYSTEM_MOVE_DIRECTIONS,
                i32::from(self.character_settings.directions),
            ),
            (SYSTEM_MOVEMENT_UNIT, self.movement_unit),
            (SYSTEM_LETTER_SPACING, self.letter_spacing),
            (SYSTEM_LINE_SPACING, self.message_spacing),
            (SYSTEM_CHOICE_SEPARATION, self.choice_separation),
        ];
        for (n, value) in values {
            vars.system.insert(n, value);
        }
        vars.screen = Some((self.screen_width, self.screen_height));
        vars.layout_resolution_multiplier = self.resolution_multiplier;
        let mode = match (self.screen_width, self.screen_height) {
            (320, 240) => 0,
            (640, 480) => 1,
            (800, 600) => 2,
            _ => -1,
        };
        vars.system.insert(SYSTEM_TILE_SIZE_MODE, mode);
        for n in SYSTEM_MASTER_VOLUMES {
            vars.system.insert(n, MASTER_VOLUME);
        }
        let bindings = DEFAULT_KEY_CONFIG_KEYBOARD
            .into_iter()
            .chain(DEFAULT_KEY_CONFIG_PAD);
        for (n, code) in SYSTEM_KEY_CONFIG_KEYBOARD
            .chain(SYSTEM_KEY_CONFIG_PAD)
            .zip(bindings)
        {
            vars.system.insert(n, code);
        }
        vars.system.insert(SYSTEM_WINDOW_SCALING, 0);
        vars.pre_v220_system_variables = self.compat.pre_v220_system_variables;
        vars.stored_play_millis = self.compat.stored_play_millis;
        vars.font_slot_strings = self.compat.font_slot_strings;
    }

    /// The values Game.exe starts the window system variables with: its
    /// system variable object's constructor (9; 14), then the window defaults
    /// once `Game.dat` is read. The constructor leaves 1..=4 at -1, but the
    /// boot then writes -1 to each of them, which resolves to
    /// [`Self::window_position_defaults`] (confirmed on v2.02a to v3.736). The
    /// rest comes from the screen (physical size, then divided by the
    /// multiplier) or the tile size (see
    /// [`Self::tile_size`]):
    ///
    /// | Variable | Screen branch | Tile branch ([`Self::windows_use_tile_branch`]) |
    /// |---|---|---|
    /// | 1 / 2 message window | `(width / 40, trunc(height × 9.5 / 15))` | `(tile / 2, trunc(tile × 9.5))` |
    /// | 3 / 4 choice window | [`Self::choice_center`] | [`Self::choice_center`] |
    /// | 5 continue icon X | `width / 2` | `10 × tile` |
    /// | 6 continue icon Y | `trunc(height × 4.3 / 15)` | `trunc(tile × 4.3)` |
    /// | 8 base font size | `width >= 800`: 28, `>= 640`: 22, else 12 | same |
    /// | 9 message speed | 120 | 120 |
    /// | 14 show choice window | 1 | 1 |
    /// | 26 / 27 choice margins | `min(width, height) / 30` | `14 / divisor` |
    /// | 125 font thickness | 5 | 5 |
    /// | 40 keyboard input X | `trunc(width × 4.7 / 20)` | `trunc(tile × 4.7)` |
    /// | 41 keyboard input Y | `trunc(height × 12.5 / 15)` | `trunc(tile × 12.5)` |
    ///
    /// Variables 40 and 41 are the 16-bit words the key input draw reads (v3.691); a
    /// game that never writes them (a name entry) has its typed text drawn at
    /// (75, 200) in a 320 x 240 game. The screen branch is divided by the multiplier like 5 and 6.
    ///
    /// The divisor is [`Self::draw_multiplier`]. Below version 2.30 the
    /// margins are -999. The Sample Game starts with 160, 68, a base font size of 12 and margins of 8.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`m` and the tile branch divisor are at least 1, and the products are of two \
                  `i32` values widened to `i64`"
    )]
    pub fn window_defaults(&self) -> [(u32, i32); 15] {
        let m = i64::from(self.resolution_multiplier.max(1));
        let (width, height) = (
            i64::from(self.screen_width) * m,
            i64::from(self.screen_height) * m,
        );
        let tile = i64::from(self.tile_size);
        let (icon_x, icon_y, margin, key_input) = if !self.windows_use_tile_branch() {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                clippy::as_conversions,
                reason = "the game truncates a float; `height` is a screen height times the \
                          multiplier, far below the 2^53 an f64 holds exactly"
            )]
            let (icon_y, key_x, key_y) = (
                (height as f64 * 4.3 / 15.0) as i64,
                (width as f64 * 4.7 / 20.0) as i64,
                (height as f64 * 12.5 / 15.0) as i64,
            );
            (
                width / 2 / m,
                icon_y / m,
                width.min(height) / 30 / m,
                (key_x / m, key_y / m),
            )
        } else {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                clippy::as_conversions,
                reason = "the game truncates a float; `tile` is a tile size, far below the 2^53 \
                          an f64 holds exactly"
            )]
            let (icon_y, key_x, key_y) = (
                (tile as f64 * 4.3) as i64,
                (tile as f64 * 4.7) as i64,
                (tile as f64 * 12.5) as i64,
            );
            (
                10 * tile,
                icon_y,
                LEGACY_WINDOW_MARGIN / self.tile_branch_divisor(),
                (key_x, key_y),
            )
        };
        let margin = if self.compat.choice_margins_enabled {
            margin
        } else {
            i64::from(NO_CHOICE_MARGIN)
        };
        // by the screen width as drawn, before the
        // multiplier.
        let base_font_size = match self.screen_width {
            800.. => 28,
            640..=799 => 22,
            _ => 12,
        };
        let int = |value: i64| i32::try_from(value).unwrap_or(0);
        // Game.exe keeps 5 and 6 as 16-bit words.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "the 16-bit truncation is Game.exe's"
        )]
        let word = |value: i64| i32::from(value as i16);
        let [message_x, message_y, choice_x, choice_y] = self.window_position_defaults();
        [
            (SYSTEM_MESSAGE_WINDOW_X, message_x),
            (SYSTEM_MESSAGE_WINDOW_Y, message_y),
            (SYSTEM_CHOICE_WINDOW_X, choice_x),
            (SYSTEM_CHOICE_WINDOW_Y, choice_y),
            (SYSTEM_CONTINUE_ICON_X, word(icon_x)),
            (SYSTEM_CONTINUE_ICON_Y, word(icon_y)),
            (SYSTEM_BASE_FONT_SIZE, base_font_size),
            (SYSTEM_MESSAGE_SPEED, DEFAULT_MESSAGE_SPEED),
            (SYSTEM_SHOW_CHOICE_WINDOW, 1),
            (SYSTEM_CHOICE_MARGIN_X, int(margin)),
            (SYSTEM_CHOICE_MARGIN_Y, int(margin)),
            (SYSTEM_FONT_THICKNESS, 5),
            (SYSTEM_KEYBOARD_INPUT_X, word(key_input.0)),
            (SYSTEM_KEYBOARD_INPUT_Y, word(key_input.1)),
            (
                SYSTEM_MESSAGE_WAIT,
                if self.adjusted_version >= MESSAGE_WAIT_DEFAULT_VERSION {
                    DEFAULT_MESSAGE_WAIT
                } else {
                    0
                },
            ),
        ]
    }

    /// 159: the gap between the choice window's rows, in logical pixels.
    pub fn choice_separation(&self) -> i32 {
        self.choice_separation
    }

    /// True if the game's choice window lets through only the keys command
    /// 126 leaves enabled for key input ([`CHOICE_KEY_INPUT_VERSION`]).
    pub fn choice_reads_key_input(&self) -> bool {
        self.compat.choice_reads_key_input
    }

    /// True if the game's confirm, cancel and sub keys follow command 126's
    /// "Key Input" table at the source: its data is below version 2.30
    /// ([`Self::legacy_choice_window`]). Confirmed in the Ver2.00 `Game.exe`,
    /// whose key update zeroes the keys while the table disables them, for
    /// every reader (the message window and command 123 included); from 3.63
    /// only the choice window reads the table
    /// ([`CHOICE_KEY_INPUT_VERSION`]). Versions in between are unconfirmed and
    /// keep the later behaviour.
    pub fn basic_keys_follow_key_input(&self) -> bool {
        self.compat.basic_keys_follow_key_input
    }

    /// True if the message window writes system variable 12 from its open flag as sampled at the
    /// start of its update: its data is below version 2.30 ([`Self::legacy_choice_window`]).
    /// Confirmed in the Ver2.01 `Game.exe` (sysvar 12 reads the sample, taken before the same update
    /// opens the message a command 101 queued or closes the open one), after the Ver2.00 trace
    /// of the same sampling. Later versions are unconfirmed and keep the open flag as it is
    /// after the main event's step.
    pub fn message_showing_is_sampled(&self) -> bool {
        self.compat.message_showing_is_sampled
    }

    /// The coordinates a write of -1 to system variables 1..=4 resolves to, in that
    /// order: the message window's `(width / 40, height × 9.5 / 15)` when
    /// screen-relative, else `(tile / 2, tile × 9.5)`, then [`Self::choice_center`].
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`m` is at least 1, and the products are of two `i32` values widened to `i64`"
    )]
    pub fn window_position_defaults(&self) -> [i32; 4] {
        let m = i64::from(self.resolution_multiplier.max(1));
        let (width, height) = (
            i64::from(self.screen_width) * m,
            i64::from(self.screen_height) * m,
        );
        let tile = i64::from(self.tile_size);
        let screen_branch = !self.windows_use_tile_branch();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "the game truncates a float; a screen height times the multiplier, or a \
                      tile size, is far below the 2^53 an f64 holds exactly"
        )]
        let (x, y) = if screen_branch {
            (width / 40 / m, (height as f64 * 9.5 / 15.0) as i64 / m)
        } else {
            (tile / 2, (tile as f64 * 9.5) as i64)
        };
        let int = |value: i64| i32::try_from(value).unwrap_or(0);
        let (choice_x, choice_y) = self.choice_center();
        [int(x), int(y), choice_x, choice_y]
    }

    /// Writes [`Self::window_defaults`] into `vars`, and gives it the coordinates
    /// a later write of -1 resolves to ([`Self::window_position_defaults`]).
    pub fn apply_window_defaults(&self, vars: &mut VariableStore) {
        vars.set_window_position_defaults(self.window_position_defaults());
        for (n, value) in self.window_defaults() {
            vars.system.insert(n, value);
        }
    }

    /// The point an automatically placed choice window's text is centered
    /// on (system variables 3 / 4 at -1): `(width / 2, height /
    /// 5)` when screen-relative, else `(10 × tile, 170 / draw multiplier)`
    /// ([`Self::draw_multiplier`]). The Sample Game's is (160, 48).
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`m` and the tile branch divisor are at least 1, and the products are of two \
                  `i32` values widened to `i64`"
    )]
    pub fn choice_center(&self) -> (i32, i32) {
        let m = i64::from(self.resolution_multiplier.max(1));
        let (width, height) = (
            i64::from(self.screen_width) * m,
            i64::from(self.screen_height) * m,
        );
        let (x, y) = if !self.windows_use_tile_branch() {
            (width / 2 / m, height / 5 / m)
        } else {
            (
                10 * i64::from(self.tile_size),
                LEGACY_CHOICE_CENTER_Y / self.tile_branch_divisor(),
            )
        };
        let int = |value: i64| i32::try_from(value).unwrap_or(0);
        (int(x), int(y))
    }
}

#[cfg(test)]
mod tests;
