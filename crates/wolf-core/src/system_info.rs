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
//! | 114 | Adjusted Version (x100) | `Game.dat` word 15, as `i16` |
//! | 115 | Game.exe Version (x100) | `VS_FIXEDFILEINFO`: major * 100 + minor / 10 |
//! | 116 | Screen Width | `Game.dat` word 16 (drawn width / multiplier) |
//! | 117 | Screen Height | `Game.dat` word 17 (drawn height / multiplier) |
//! | 118 | Tile Size | `Game.dat` settings byte 0, as `i8` |
//! | 119 | Screen Resolution Multiplier | global, 1 or 2 |
//! | 156 | Character Movement Unit (0: 0.5 / 1: 1) | `Game.dat` settings byte 8, as `i8` |
//! | 159 | Choice Separation (px) | `Game.dat` settings byte 12, as `i8` |
//!
//! It also gives the window system variables their starting values
//! ([`SystemInfo::window_defaults`]), which events can change.

use wolf_parsers::{WolfEncoding, WolfGameDat};

use crate::actor::CharacterSettings;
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
pub const SYSTEM_SCREEN_HEIGHT: u32 = 117;
pub const SYSTEM_TILE_SIZE: u32 = 118;
/// 84: the tile size as a mode, 0 for 16 pixels (320 x 240), 1 for 32 (640 x
/// 480) and 2 otherwise. Unused from version 3.
pub const SYSTEM_TILE_SIZE_MODE: u32 = 84;
/// 100..=102: the master volumes of BGM, BGS and SE, which start at 100.
pub const SYSTEM_MASTER_VOLUMES: std::ops::RangeInclusive<u32> = 100..=102;
/// What the master volumes start at.
const MASTER_VOLUME: i32 = 100;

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

/// System variables events cannot write: the editor's `[RO]` entries that
/// Game.exe's setter has no case for (variable 20 "Choice Cursor
/// Position" maps to a case that only returns). Its switch covers
/// `0..=150` and drops everything above, so 155..=160 are read-only too. Variable 84 ([`SYSTEM_TILE_SIZE_MODE`]) is a getter of the
/// tile size, so a save load must not bring back another mode.
pub const READ_ONLY_SYSTEM: [u32; 28] = [
    20, 24, 30, 31, 32, 39, 43, 44, 45, 46, 47, 84, 108, 111, 112, 114, 115, 116, 117, 118, 119,
    143, 155, 156, 157, 158, 159, 160,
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
    std::array::from_fn(|speed| {
        words
            .get(first + 2 * speed)
            .copied()
            .filter(|&advance| advance > 0)
            .unwrap_or(DEFAULT_SPEED_TABLE[speed])
    })
}

/// `Game.dat` word holding the adjusted version (sys 114).
const WORD_ADJUSTED_VERSION: usize = 15;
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
/// `Game.dat` settings byte holding "Character Movement Direction" (4 or 8;
/// read by random moves and faces).
const SETTING_MOVE_DIRECTIONS: usize = 2;
/// Game.dat settings byte 39, read by command 140: when
/// 1, a sound's volume of 0 plays at 100 %.
const SETTING_ZERO_VOLUME_IS_FULL: usize = 39;
/// Game.dat settings byte 5, read by the character
/// graphics: when 1, characters cast shadows
const SETTING_SHADOWS: usize = 5;
/// `Game.dat` settings byte holding "Choice Separation" (sys 159): the gap
/// between the choice window's rows. The Sample Game's
/// is 5.
const SETTING_CHOICE_SEPARATION: usize = 12;
/// `Game.dat` settings byte holding "Line Spacing" (sys 158): the pixels
/// (in units of half the draw multiplier) a line break adds under message
/// text.
const SETTING_LINE_SPACING: usize = 11;
/// The length of the settings vector from which the line spacing is read
/// from `Game.dat`: the vector of the confirmed the UTF-8 3.x game, Sample and v3
/// executables. The v2 game's is 0x15 bytes and v2.24's 0x16.
const LINE_SPACING_SETTINGS_LEN: usize = 0x26;
/// The length of the settings vector that has byte 35, the one the window
/// defaults and the choice window's placement read. The v2 game's
/// vector (0x15 bytes) and
/// v2.24's (0x16) lack it.
const WINDOW_BRANCH_SETTINGS_LEN: usize = 36;
/// `Game.dat` settings byte 14: the font mode (read by the font
/// manager's init; the editor's "Font Type" / "Retro Mode").
const SETTING_FONT_MODE: usize = 14;
/// System variable 156 "Character Movement Unit".
const SYSTEM_MOVEMENT_UNIT: u32 = 156;
/// System variable 155, "[RO] Character Movement Direction (4/8)": the
/// `Game.dat` settings byte 2 ([`SETTING_MOVE_DIRECTIONS`]).
const SYSTEM_MOVE_DIRECTIONS: u32 = 155;
/// System variables 71 and 72, "Mouse X / Y", in pixels of the
/// game's screen; the runner refreshes them every tick.
pub const SYSTEM_MOUSE_X: u32 = 71;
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
/// System string 60 "[P] title bar override": when not empty, the window's
/// title, with `<TITLE>`, `<TITLE_PLUS>` and `<SOFT>` replaced
/// ([`title_bar`]).
pub const SYSTEM_STRING_TITLE_BAR: u32 = 60;

/// What `<SOFT>` stands for in software mode, where it marks the title bar.
const SOFTWARE_MODE_TAG: &str = "【ソフトウェア】";

/// The title bar `template` (system string 60) gives: `<TITLE>` is the game's
/// main title, `<TITLE_PLUS>` its additional title, and `<SOFT>` the
/// software-mode mark when `software` and nothing otherwise. The tags are
/// replaced once, left to right, so a title that holds a tag is not expanded
/// again.
pub fn title_bar(template: &str, title: &str, title_plus: &str, software: bool) -> String {
    let mut shown = String::with_capacity(template.len() + title.len() + title_plus.len());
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
    /// The engine's constant of 2 per unit of scale: the older executables
    /// (`Game.dat` settings vectors below [`LINE_SPACING_SETTINGS_LEN`], the v2
    /// game and v2.24) are not confirmed.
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
    /// screen branch ([`Self::with_legacy`] switches): only a vector of
    /// [`LINE_SPACING_SETTINGS_LEN`] bytes or more is read, since that is
    /// the executable that was confirmed (section 10.1, "Open for the older
    /// builds"); a shorter one keeps [`Self::Fixed`].
    pub fn from_settings(settings: &[u8]) -> Self {
        if settings.len() < LINE_SPACING_SETTINGS_LEN {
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
pub const SYSTEM_MESSAGE_WINDOW_Y: u32 = 2;
pub const SYSTEM_CHOICE_WINDOW_X: u32 = 3;
pub const SYSTEM_CHOICE_WINDOW_Y: u32 = 4;
/// System variables 5 / 6 "Message Continue Icon X / Y" (the editor adds
/// "Add to Sys1 / Sys2"; the icon's draw reads Sys 5 alone and
/// adds Sys 6 to Sys 2).
pub const SYSTEM_CONTINUE_ICON_X: u32 = 5;
pub const SYSTEM_CONTINUE_ICON_Y: u32 = 6;
/// System variable 14 "Show Choice Window? (1: ON)".
pub const SYSTEM_SHOW_CHOICE_WINDOW: u32 = 14;
/// System variable 8 "Base Font Size": the size message and choice windows
/// start their text at.
pub const SYSTEM_BASE_FONT_SIZE: u32 = 8;
/// System variables 15 / 16 "Direction Key Repeat First / Next Wait
/// (frames)" (setters
/// keep them at 1 or more), read by the key repeat of `Input::update`.
pub const SYSTEM_KEY_REPEAT_FIRST: u32 = 15;
pub const SYSTEM_KEY_REPEAT_NEXT: u32 = 16;
/// System variables 15 / 16 before any event sets them.
pub const DEFAULT_KEY_REPEAT_FIRST: i32 = 16;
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
pub const SYSTEM_CHOICE_CURSOR_SE: u32 = 18;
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
pub const SYSTEM_REPEAT_CANCEL: u32 = 60;
/// 9 "Message Speed (X chars/s)": what the message window's typewriter
/// adds per frame, over 30.
pub const SYSTEM_MESSAGE_SPEED: u32 = 9;
/// System variable 9's value before any event sets it.
pub const DEFAULT_MESSAGE_SPEED: i32 = 120;
/// System variable 23 "Ruby Font Size" (setter,
/// negatives stored as 0): the rubies' size before any `\fR`, taken as a
/// message window or text opens. Game.exe writes it only through the setter, so
/// it is 0 until an event sets it.
pub const SYSTEM_RUBY_FONT_SIZE: u32 = 23;
/// System variables 26 / 27 "Choice Window X / Y Margin" (setters from
/// version 2.30). The
/// brief's "Sys 25 / Sys 26" are one off: 25 is "Current Save".
pub const SYSTEM_CHOICE_MARGIN_X: u32 = 26;
pub const SYSTEM_CHOICE_MARGIN_Y: u32 = 27;
/// The adjusted version from which the choice window has margins (`0xe6`).
pub const CHOICE_MARGIN_VERSION: i32 = 230;
/// Choice margins below [`CHOICE_MARGIN_VERSION`].
const NO_CHOICE_MARGIN: i32 = -999;

/// The `Game.dat` footer byte of WOLF RPG Editor 2.0x data (`0xC3` is 2.1x,
/// `0xC4` 2.20 and later).
pub const V2_GAME_DAT_FOOTER: u8 = 0xC2;

/// The values behind system variables 111..=119.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemInfo {
    /// 111: the game window has the focus.
    pub window_active: bool,
    /// 112: started from the editor's test play.
    pub test_play: bool,
    /// 114: the version the game data asks Game.exe to behave as (x100).
    pub adjusted_version: i32,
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
    /// The choice window is the one of data below version 2.30: sized from the
    /// tile size, no margins (not a system variable). The gate is the
    /// `Game.dat` footer byte `0xC2` (2.0x data) or an adjusted version below
    /// 2.30, which is the word Game.exe compares.
    pub legacy_choice_window: bool,
    /// The target runs the confirmed executable's legacy window branch (what
    /// its runtime settings cell 35 selects, read by the
    /// window defaults and the choice window's placement):
    /// the defaults from the tile size, not the screen
    /// size, and the line spacing scaled by the tile. No `Game.dat` byte
    /// gives it (the UTF-8 3.x game's byte 35 is 1 and the cell 0); the executable's own initial
    /// value is the screen branch. Set by the host from the
    /// target ([`Self::with_legacy_windows`]); not a system variable.
    pub legacy_windows: bool,
    /// `Game.dat`'s settings vector is shorter than
    /// [`WINDOW_BRANCH_SETTINGS_LEN`]: the v2 game's and v2.24's, whose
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
    let step = BASE_FPS / if fps < 1 { 1 } else { fps };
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
            game_exe_version: GAME_EXE_VERSION,
            screen_width: 640,
            screen_height: 480,
            tile_size: 32,
            resolution_multiplier: 1,
            movement_unit: 0,
            hero_speed_table: DEFAULT_SPEED_TABLE,
            event_speed_table: DEFAULT_SPEED_TABLE,
            message_spacing: DEFAULT_LINE_SPACING_UNITS,
            choice_separation: DEFAULT_CHOICE_SEPARATION,
            hero_full_hitbox: false,
            // Provisional: Game.exe's values for settings bytes 1 and 2
            // before Game.dat is read are not confirmed.
            character_settings: CharacterSettings::default(),
            zero_volume_is_full: false,
            // Provisional: not confirmed before Game.dat is read.
            shadows: false,
            legacy_choice_window: false,
            legacy_windows: false,
            short_settings: false,
            line_spacing: LineSpacing::Fixed,
            text_encoding: WolfEncoding::ShiftJis,
            native_save_magic: None,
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
    /// The values with the target's `legacy_windows` flag set, which the line
    /// spacing follows.
    #[must_use]
    pub fn with_legacy_windows(mut self, legacy: bool) -> Self {
        self.legacy_windows = legacy;
        self.line_spacing = self.line_spacing.with_legacy(legacy);
        self
    }

    /// True if the window defaults and the choice center take the tile
    /// branch ([`Self::window_defaults`], [`Self::choice_center`]): the
    /// target runs the executable's legacy branch ([`Self::legacy_windows`]),
    /// or `Game.dat`'s settings vector has no byte 35 ([`Self::short_settings`]).
    ///
    /// The second case is the behaviour kept from before the branch followed
    /// the target: those games' executables (the v2 game, v2.24) are unconfirmed,
    /// and with the file byte absent (not 1) their windows were always laid out
    /// from the tile size. Nothing confirmed says that is right, nothing
    /// contradicts it, and no golden checks it. A game without a `Game.dat`
    /// keeps the screen branch, the executable's own initial cell.
    /// Only the window defaults and the choice center ask: the picture order
    /// and the line spacing follow [`Self::legacy_windows`] alone.
    pub fn windows_use_tile_branch(&self) -> bool {
        self.legacy_windows || self.short_settings
    }

    /// What the tile branch divides its margin and choice center height by:
    /// [`Self::draw_multiplier`] for the confirmed legacy branch, variable 119
    /// for the short-vector games, which kept the division they always had.
    fn tile_branch_divisor(&self) -> i64 {
        if self.legacy_windows {
            self.draw_multiplier()
        } else {
            i64::from(self.resolution_multiplier.max(1))
        }
    }

    /// The scale the legacy window branch divides by (at draw
    /// time, `golden_findings_round3b.md` sections 4 and 7): the one the
    /// engine draws the game's world at, 2 for a game of up to 320 x 240,
    /// else [`Self::resolution_multiplier`]. Not variable 119, which stays 1
    /// in a small game; what sets is not confirmed.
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
        let adjusted_version = word(WORD_ADJUSTED_VERSION, defaults.adjusted_version);
        let game_exe_version = if (300..defaults.adjusted_version).contains(&adjusted_version) {
            adjusted_version
        } else {
            defaults.game_exe_version
        };
        Self {
            adjusted_version,
            game_exe_version,
            screen_width: word(WORD_SCREEN_WIDTH, resolution(game.resolution_width)),
            screen_height: word(WORD_SCREEN_HEIGHT, resolution(game.resolution_height)),
            tile_size: setting(SETTING_TILE_SIZE)
                .map_or(defaults.tile_size, |b| i32::from(b.cast_signed())),
            movement_unit: setting(SETTING_MOVEMENT_UNIT)
                .map_or(defaults.movement_unit, |b| i32::from(b.cast_signed())),
            hero_speed_table: speed_table(&game.words, WORD_HERO_SPEED),
            event_speed_table: speed_table(&game.words, WORD_EVENT_SPEED),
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
            },
            // Settings that stop short of byte 39 (v2.0x to v2.30) predate the switch, and those
            // games' volume 0 already plays at full.
            zero_volume_is_full: setting(SETTING_ZERO_VOLUME_IS_FULL).map_or(
                game.settings_bytes.len() <= SETTING_ZERO_VOLUME_IS_FULL,
                |b| b == 1,
            ),
            shadows: setting(SETTING_SHADOWS).map_or(defaults.shadows, |b| b == 1),
            legacy_choice_window: game.footer_byte == V2_GAME_DAT_FOOTER
                || word(WORD_ADJUSTED_VERSION, defaults.adjusted_version) < CHOICE_MARGIN_VERSION,
            short_settings: game.settings_bytes.len() < WINDOW_BRANCH_SETTINGS_LEN,
            line_spacing: LineSpacing::from_settings(&game.settings_bytes),
            text_encoding: WolfEncoding::from_is_utf8(game.is_utf8),
            native_save_magic: Some(deduce_native_save_magic(
                game.settings_bytes.len(),
                game.footer_byte,
                game.is_utf8,
                word(WORD_ADJUSTED_VERSION, defaults.adjusted_version),
            )),
            font_mode: setting(SETTING_FONT_MODE)
                .map_or(defaults.font_mode, FontMode::from_settings_byte),
            frame_step: frame_step(game.fps),
            ..defaults
        }
    }

    /// Ticks a step of `units` half tiles takes at `move_speed` for the
    /// hero (`is_hero`) or a map event: the distance (`tile_size * 2 * units`
    /// quarter pixels) over the speed table's advance per frame, at least 1.
    pub fn step_duration(&self, is_hero: bool, move_speed: u8, units: i32) -> u8 {
        let table = if is_hero {
            &self.hero_speed_table
        } else {
            &self.event_speed_table
        };
        let advance = i32::from(table[usize::from(move_speed).min(6)].max(1));
        let distance = self
            .tile_size
            .saturating_mul(2)
            .saturating_mul(units.max(1));
        u8::try_from((distance / advance).max(1)).unwrap_or(u8::MAX)
    }

    /// Writes the values into `vars`' system variables 111..=119 (113 is
    /// unused and reads 0), 155, 156, 158 and 159, then 84 and the master
    /// volumes 100..=102.
    pub fn apply(&self, vars: &mut VariableStore) {
        let values = [
            (SYSTEM_WINDOW_ACTIVE, i32::from(self.window_active)),
            (112, i32::from(self.test_play)),
            (114, self.adjusted_version),
            (115, self.game_exe_version),
            (SYSTEM_SCREEN_WIDTH, self.screen_width),
            (SYSTEM_SCREEN_HEIGHT, self.screen_height),
            (SYSTEM_TILE_SIZE, self.tile_size),
            (119, self.resolution_multiplier),
            (
                SYSTEM_MOVE_DIRECTIONS,
                i32::from(self.character_settings.directions),
            ),
            (SYSTEM_MOVEMENT_UNIT, self.movement_unit),
            (SYSTEM_LINE_SPACING, self.message_spacing),
            (SYSTEM_CHOICE_SEPARATION, self.choice_separation),
        ];
        for (n, value) in values {
            vars.system.insert(n, value);
        }
        let mode = match self.tile_size {
            16 => 0,
            32 => 1,
            _ => 2,
        };
        vars.system.insert(SYSTEM_TILE_SIZE_MODE, mode);
        for n in SYSTEM_MASTER_VOLUMES {
            vars.system.insert(n, MASTER_VOLUME);
        }
    }

    /// The values Game.exe starts the window system variables with: its
    /// system variable object's constructor (1..=4;
    /// 9; 14), then the window defaults once `Game.dat` is read,
    /// from the screen (physical size, then divided by the
    /// multiplier) or the tile size (see
    /// [`Self::tile_size`]):
    ///
    /// | Variable | Screen branch | Tile branch ([`Self::windows_use_tile_branch`]) |
    /// |---|---|---|
    /// | 1..=4 window positions | -1 | -1 |
    /// | 5 continue icon X | `width / 2` | `10 × tile` |
    /// | 6 continue icon Y | `trunc(height × 4.3 / 15)` | `trunc(tile × 4.3)` |
    /// | 8 base font size | `width >= 800`: 28, `>= 640`: 22, else 12 | same |
    /// | 9 message speed | 120 | 120 |
    /// | 14 show choice window | 1 | 1 |
    /// | 26 / 27 choice margins | `min(width, height) / 30` | `14 / divisor` |
    /// | 125 font thickness | 5 | 5 |
    ///
    /// The divisor is [`Self::draw_multiplier`] for the legacy target and
    /// variable 119 for a short settings vector. Below version 2.30 the
    /// margins are -999. The Sample Game starts with 160, 68, a base font size of 12 and margins of 8.
    pub fn window_defaults(&self) -> [(u32, i32); 12] {
        let m = i64::from(self.resolution_multiplier.max(1));
        let (width, height) = (
            i64::from(self.screen_width) * m,
            i64::from(self.screen_height) * m,
        );
        let tile = i64::from(self.tile_size);
        let (icon_x, icon_y, margin) = if !self.windows_use_tile_branch() {
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            let icon_y = (height as f64 * 4.3 / 15.0) as i64;
            (width / 2 / m, icon_y / m, width.min(height) / 30 / m)
        } else {
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            let icon_y = (tile as f64 * 4.3) as i64;
            (
                10 * tile,
                icon_y,
                LEGACY_WINDOW_MARGIN / self.tile_branch_divisor(),
            )
        };
        let margin = if self.adjusted_version >= CHOICE_MARGIN_VERSION {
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
        #[allow(clippy::cast_possible_truncation)]
        let word = |value: i64| i32::from(value as i16);
        [
            (SYSTEM_MESSAGE_WINDOW_X, -1),
            (SYSTEM_MESSAGE_WINDOW_Y, -1),
            (SYSTEM_CHOICE_WINDOW_X, -1),
            (SYSTEM_CHOICE_WINDOW_Y, -1),
            (SYSTEM_CONTINUE_ICON_X, word(icon_x)),
            (SYSTEM_CONTINUE_ICON_Y, word(icon_y)),
            (SYSTEM_BASE_FONT_SIZE, base_font_size),
            (SYSTEM_MESSAGE_SPEED, DEFAULT_MESSAGE_SPEED),
            (SYSTEM_SHOW_CHOICE_WINDOW, 1),
            (SYSTEM_CHOICE_MARGIN_X, int(margin)),
            (SYSTEM_CHOICE_MARGIN_Y, int(margin)),
            (SYSTEM_FONT_THICKNESS, 5),
        ]
    }

    /// 159: the gap between the choice window's rows, in logical pixels.
    pub fn choice_separation(&self) -> i32 {
        self.choice_separation
    }

    /// True if the game's choice window lets through only the keys command
    /// 126 leaves enabled for key input ([`CHOICE_KEY_INPUT_VERSION`]).
    pub fn choice_reads_key_input(&self) -> bool {
        self.adjusted_version >= CHOICE_KEY_INPUT_VERSION
    }

    /// Writes [`Self::window_defaults`] into `vars`.
    pub fn apply_window_defaults(&self, vars: &mut VariableStore) {
        for (n, value) in self.window_defaults() {
            vars.system.insert(n, value);
        }
    }

    /// The point an automatically placed choice window's text is centered
    /// on (system variables 3 / 4 at -1): `(width / 2, height /
    /// 5)` when screen-relative, else `(10 × tile, 170 / draw multiplier)`
    /// ([`Self::draw_multiplier`]). The Sample Game's is (160, 48).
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
mod tests {
    use super::*;
    use crate::variables::EventScope;
    use pretty_assertions::assert_eq;

    const SCOPE: EventScope = EventScope {
        map_id: 1,
        event_id: 0,
    };

    #[test]
    fn tile_size_mode_is_read_only() {
        assert!(is_read_only_system(SYSTEM_TILE_SIZE_MODE));
    }

    fn game_dat(settings: Vec<u8>, words: Vec<u16>) -> WolfGameDat {
        WolfGameDat {
            is_utf8: true,
            settings_bytes: settings,
            fps: 60,
            base_font_size: 16,
            tile_size: 16,
            title: Default::default(),
            magic_string: Default::default(),
            decrypt_key: Vec::new(),
            font: Default::default(),
            sub_fonts: Default::default(),
            default_pc_graphic: Default::default(),
            title_plus: None,
            strings: Vec::new(),
            file_size: 0,
            unknown_size: 0,
            words,
            resolution_width: 320,
            resolution_height: 240,
            int_offset1: 0,
            int_offset2: 0,
            payload: Vec::new(),
            footer_byte: 0xC4,
        }
    }

    /// The Sample Game's `Game.dat` words and first ten settings bytes.
    fn sample_game() -> WolfGameDat {
        let words = vec![
            0, 1, 1, 2, 2, 4, 4, 8, 8, 16, 16, 32, 32, 64, 64, 10_000, 320, 240, 369, 0, 0, 27_000,
            1_000,
        ];
        game_dat(vec![16, 8, 8, 1, 60, 1, 1, 3, 0, 1], words)
    }

    #[test]
    fn sys_115_follows_a_pinned_editor_version() {
        let with_version = |version: u16| {
            let mut game = sample_game();
            game.words[WORD_ADJUSTED_VERSION] = version;
            let info = SystemInfo::from_game_dat(&game);
            (info.adjusted_version, info.game_exe_version)
        };
        // A v3.30 game's Game.dat pins 330 and its start map compares it.
        assert_eq!(with_version(330), (330, 330));
        assert_eq!(with_version(300), (300, 300));
        assert_eq!(with_version(10_000), (10_000, 369), "\"Latest\"");
        assert_eq!(with_version(299), (299, 369), "before the v3 line");
        assert_eq!(with_version(0), (0, 369));
        let mut vars = VariableStore::new();
        let mut game = sample_game();
        game.words[WORD_ADJUSTED_VERSION] = 330;
        SystemInfo::from_game_dat(&game).apply(&mut vars);
        assert_eq!(vars.system.get(&115), Some(&330));
        assert_eq!(vars.system.get(&114), Some(&330));
    }

    /// `Game.dat` words 1..=14 as Siblings and the Sample Game hold them.
    fn game_with_speed_words(words: [u16; 14]) -> WolfGameDat {
        let mut game = sample_game();
        game.words[1..=14].copy_from_slice(&words);
        game
    }

    #[test]
    fn speed_tables_come_from_alternating_game_dat_words() {
        let game = game_with_speed_words([1, 1, 2, 2, 3, 3, 4, 4, 12, 12, 16, 16, 32, 32]);
        let info = SystemInfo::from_game_dat(&game);
        assert_eq!(info.hero_speed_table, [1, 2, 3, 4, 12, 16, 32]);
        assert_eq!(info.event_speed_table, [1, 2, 3, 4, 12, 16, 32]);
        let game = game_with_speed_words([1, 9, 2, 8, 4, 7, 8, 6, 16, 5, 32, 4, 64, 3]);
        let info = SystemInfo::from_game_dat(&game);
        assert_eq!(info.hero_speed_table, [1, 2, 4, 8, 16, 32, 64]);
        assert_eq!(info.event_speed_table, [9, 8, 7, 6, 5, 4, 3]);
    }

    #[test]
    fn a_zero_or_missing_speed_word_keeps_the_standard_advance() {
        let mut game = game_with_speed_words([0; 14]);
        assert_eq!(
            SystemInfo::from_game_dat(&game).hero_speed_table,
            [1, 2, 4, 8, 16, 32, 64]
        );
        game.words.truncate(6);
        game.words[1] = 5;
        let info = SystemInfo::from_game_dat(&game);
        assert_eq!(info.hero_speed_table, [5, 2, 4, 8, 16, 32, 64]);
        assert_eq!(info.event_speed_table, [1, 2, 4, 8, 16, 32, 64]);
    }

    #[test]
    fn step_duration_follows_the_speed_table_and_tile_size() {
        let sample = SystemInfo {
            tile_size: 16,
            ..SystemInfo::default()
        };
        assert_eq!(sample.step_duration(true, 3, 1), 4, "half tile");
        assert_eq!(sample.step_duration(true, 3, 2), 8, "whole tile");
        let siblings = SystemInfo {
            tile_size: 16,
            hero_speed_table: [1, 2, 3, 4, 12, 16, 32],
            ..SystemInfo::default()
        };
        assert_eq!(siblings.step_duration(true, 3, 1), 8);
        assert_eq!(siblings.step_duration(true, 3, 2), 16);
        assert_eq!(siblings.step_duration(false, 3, 2), 8, "events keep theirs");
        let faceless = SystemInfo {
            tile_size: 32,
            hero_speed_table: [1, 2, 4, 16, 32, 64, 128],
            ..SystemInfo::default()
        };
        assert_eq!(faceless.step_duration(true, 3, 1), 4);
        assert_eq!(faceless.step_duration(true, 3, 2), 8);
        assert_eq!(sample.step_duration(true, 200, 2), 1, "past the table");
        assert_eq!(sample.step_duration(true, 0, 0), 32, "units of at least 1");
    }

    #[test]
    fn reads_the_sample_games_values() {
        let info = SystemInfo::from_game_dat(&sample_game());
        assert_eq!(info.step_unit(), StepUnit::Half, "\"0.5 Tile\"");
        assert_eq!(
            info,
            SystemInfo {
                window_active: true,
                test_play: false,
                adjusted_version: 10_000,
                game_exe_version: 369,
                screen_width: 320,
                screen_height: 240,
                tile_size: 16,
                resolution_multiplier: 1,
                movement_unit: 0,
                // The sample's speed words are the standard doubling.
                hero_speed_table: [1, 2, 4, 8, 16, 32, 64],
                event_speed_table: [1, 2, 4, 8, 16, 32, 64],
                // The ten settings bytes stop short of bytes 11 and 12.
                message_spacing: 6,
                choice_separation: 6,
                hero_full_hitbox: true,
                character_settings: CharacterSettings {
                    diagonal_sprites: true,
                    directions: 8,
                },
                // The ten settings bytes stop short of byte 39: v2 games play volume 0 at full.
                zero_volume_is_full: true,
                shadows: true,
                legacy_choice_window: false,
                legacy_windows: false,
                // The ten settings bytes stop short of byte 35.
                short_settings: true,
                line_spacing: LineSpacing::Fixed,
                text_encoding: WolfEncoding::Utf8,
                // Ten settings bytes: a build whose saves are not decoded.
                // 10 settings bytes: no longer than v2.24's, so a v2 game.
                native_save_magic: Some(0x7D),
                font_mode: FontMode::Smooth,
                frame_step: 1,
            }
        );
    }

    /// A `Game.dat` settings vector of `len` bytes with the tile size `tile` (byte 0).
    fn spacing_settings(len: usize, tile: u8) -> Vec<u8> {
        let mut settings = vec![0; len];
        settings[0] = tile;
        settings
    }

    /// The rule of a vector of `len` bytes and tile size `tile` in the
    /// `legacy` branch or the screen one.
    fn rule(len: usize, tile: u8, legacy: bool) -> LineSpacing {
        LineSpacing::from_settings(&spacing_settings(len, tile)).with_legacy(legacy)
    }

    #[test]
    fn the_draw_multiplier_is_twice_the_scale_of_the_frame_the_text_is_laid_out_on() {
        assert_eq!(draw_multiplier(1), 2, "the logical frame, retro included");
        assert_eq!(draw_multiplier(2), 4);
    }

    #[test]
    fn the_screen_branch_is_the_variable_times_half_the_draw_multiplier() {
        // Sample at 640 x 480 (byte 11 = 3, scale 2): `trunc(4 * 3 / 2) = 6`,
        // whatever the tile size.
        for tile in [16, 32] {
            let rule = rule(0x29, tile, false);
            assert_eq!(rule.message_units(2, 3), 3);
            assert_eq!(rule.pixels(3, 2), 6);
            assert_eq!(rule.pixels(0, 2), 0);
            // Odd products truncate: 5 * 2 / 2 = 5, 5 * 4 / 2 = 10.
            assert_eq!(rule.pixels(5, 1), 5);
            assert_eq!(rule.pixels(-1, 1), -1);
        }
        assert_eq!(rule(0x29, 16, false).pixels(9, 1), 9);
    }

    #[test]
    fn v300_utf8_choices_are_the_variable_scaled_by_the_tile_then_halved_by_e0() {
        // Byte 12 = 9, tile 16, scale 1 (e0 = 2): `units' = trunc(9 * 16 / 32)
        // = 4`, `trunc(2 * 4 / 2) = 4` logical pixels: rows 12 + 4 = 16 apart.
        let rule = rule(0x29, 16, true);
        assert_eq!(rule.pixels(9, 1), 4);
        // The same rule at 2x (the presentation frame): twice that.
        assert_eq!(rule.pixels(9, 2), 8);
    }

    #[test]
    fn v300_utf8_messages_are_three_logical_pixels() {
        // Byte 11 = 6: `units' = 3`, `trunc(2 * 3 / 2) = 3`.
        let rule = rule(0x29, 16, true);
        assert_eq!(rule.message_units(2, 6), 6);
        assert_eq!(rule.pixels(6, 1), 3);
    }

    #[test]
    fn the_legacy_tile_is_capped_at_32() {
        assert_eq!(rule(0x29, 32, true).pixels(6, 1), 6);
        assert_eq!(rule(0x29, 48, true).pixels(6, 1), 6);
        // A negative byte reads as a signed one and shrinks the spacing.
        assert_eq!(rule(0x29, 0xf0, true).pixels(6, 2), -6);
    }

    #[test]
    fn the_space_override_scales_by_the_tile_after_the_halving_in_the_legacy_branch() {
        // Screen: `trunc(e0 * override / 2)`, as the variables.
        let screen = rule(0x29, 16, false);
        assert_eq!(screen.override_pixels(5, 2), 10);
        assert_eq!(screen.override_pixels(5, 1), 5);
        // Legacy, tile 16: `trunc(e0 * 5 / 2)` first, then `* 16 / 32`. At
        // e0 = 2 that is 5 -> 2, as the variables' order gives.
        let legacy = rule(0x29, 16, true);
        assert_eq!(legacy.override_pixels(5, 1), 2);
        assert_eq!(legacy.override_pixels(7, 1), 3);
        assert_eq!(legacy.pixels(7, 1), 3);
        // At e0 = 4 the orders part: `trunc(4 * 5 / 2) = 10` -> 5, where the
        // variables give `trunc(5 * 16 / 32) = 2` -> `trunc(4 * 2 / 2) = 4`.
        assert_eq!(legacy.override_pixels(5, 2), 5);
        assert_eq!(legacy.pixels(5, 2), 4);
    }

    #[test]
    fn the_settings_length_picks_the_build_whose_saves_are_written() {
        let magic = |len: usize| {
            SystemInfo::from_game_dat(&game_dat(vec![0; len], Vec::new())).native_save_magic
        };
        // Every historical length names its build's magic.
        assert_eq!(
            [0x14, 0x15, 0x16, 0x20, 0x23, 0x26, 0x29, 0x2b].map(magic),
            [0x7B, 0x7D, 0x80, 0x9E, 0x9E, 0x9B, 0x9E, 0xA0].map(Some)
        );
        // No parsed `Game.dat` is left without one: a custom length is
        // deduced. The fixture is UTF-8 with a late version, so settings
        // longer than v2.24's are a UTF-8 3.x build, and shorter a v2 game.
        assert_eq!([0, 0x13].map(magic), [Some(0x7D); 2]);
        assert_eq!([0x17, 0x27, 0x2a, 0x2c, 0x80].map(magic), [Some(0x9B); 5]);
    }

    #[test]
    fn an_unlisted_settings_length_is_deduced_from_the_footer_text_and_version() {
        let deduce = deduce_native_save_magic;
        // Table lengths ignore the other inputs.
        assert_eq!(deduce(0x20, V2_GAME_DAT_FOOTER, true, 100), 0x9E);
        assert_eq!(deduce(0x23, 0x00, false, 100), 0x9E);
        assert_eq!(deduce(0x14, 0x00, true, 400), 0x7B);
        // A v2 footer, an old version or short settings: the v2 game.
        assert_eq!(deduce(0x30, V2_GAME_DAT_FOOTER, true, 400), 0x7D);
        // `0xCC` is the Pro `CommonEvent.dat` footer, not a `Game.dat` one.
        assert_eq!(deduce(0x30, 0xCC, true, 400), 0x9B);
        assert_eq!(deduce(0x30, 0x00, false, 219), 0x7D);
        assert_eq!(deduce(0x10, 0x00, false, 400), 0x7D);
        // Then UTF-8, then a late version, then the Sample Game build.
        assert_eq!(deduce(0x30, 0x00, true, 400), 0x9B);
        assert_eq!(deduce(0x30, 0x00, false, 370), 0xA0);
        assert_eq!(deduce(0x30, 0x00, false, 369), 0x9E);
        assert_eq!(deduce(0x17, 0x00, false, 220), 0x9E);
    }

    #[test]
    fn data_below_0x26_settings_bytes_keeps_the_fixed_constant() {
        // The v2 game (0x15 bytes) and v2.24 (0x16): unconfirmed executables.
        for len in [0x15, 0x16, 0x25] {
            for legacy in [false, true] {
                let rule = rule(len, 16, legacy);
                assert_eq!(rule, LineSpacing::Fixed, "{len:#x} bytes");
                assert_eq!(rule.message_units(2, 6), 2);
                assert_eq!(rule.pixels(2, 2), 4);
                assert_eq!(rule.override_pixels(2, 1), 2);
            }
        }
        assert_ne!(rule(0x26, 16, false), LineSpacing::Fixed);
    }

    #[test]
    fn the_legacy_flag_and_the_tile_size_come_from_the_target_and_game_dat() {
        let mut game = sample_game();
        assert_eq!(
            SystemInfo::from_game_dat(&game).line_spacing,
            LineSpacing::Fixed
        );
        game.settings_bytes = spacing_settings(0x29, 16);
        game.settings_bytes[11] = 3;
        let info = SystemInfo::from_game_dat(&game);
        assert!(!info.legacy_windows);
        assert_eq!(
            info.line_spacing,
            LineSpacing::GameDat {
                tile: 16,
                legacy: false
            }
        );
        assert_eq!(info.line_spacing.message_units(2, info.message_spacing), 3);
        let info = info.with_legacy_windows(true);
        assert!(info.legacy_windows);
        assert_eq!(
            info.line_spacing,
            LineSpacing::GameDat {
                tile: 16,
                legacy: true
            }
        );
        // Not settings byte 35 of the file: it is 1 in the UTF-8 3.x game's.
        game.settings_bytes[35] = 1;
        assert!(!SystemInfo::from_game_dat(&game).legacy_windows);
    }

    #[test]
    fn variables_158_and_159_start_at_bytes_11_and_12_or_the_initialisers_6() {
        let at = |vars: &VariableStore, n: u32| vars.get_int(SCOPE, 9_000_000 + n.cast_signed());
        let mut game = sample_game();
        game.settings_bytes = spacing_settings(0x29, 16);
        game.settings_bytes[11] = 3;
        game.settings_bytes[12] = 5;
        let mut vars = VariableStore::new();
        SystemInfo::from_game_dat(&game).apply(&mut vars);
        assert_eq!((at(&vars, 158), at(&vars, 159)), (3, 5));
        // A vector too short for byte 11 or 12 keeps the executable's 6 there.
        for (len, expected) in [(0, (6, 6)), (11, (6, 6)), (12, (0, 6)), (13, (0, 0))] {
            game.settings_bytes = vec![0; len];
            let mut vars = VariableStore::new();
            SystemInfo::from_game_dat(&game).apply(&mut vars);
            assert_eq!((at(&vars, 158), at(&vars, 159)), expected, "{len} bytes");
        }
        // Both are read-only for events (the setter stops at 150).
        assert!(!vars.set_int(SCOPE, 9_000_000 + 158, 1));
    }

    #[test]
    fn the_font_mode_is_settings_byte_14() {
        // The Sample Game's byte 14 is 0; the UTF-8 3.x game's is 2 (retro). A Game.dat
        // that stops short of it, and a value no target has, read as smooth.
        let mut game = sample_game();
        assert_eq!(SystemInfo::from_game_dat(&game).font_mode, FontMode::Smooth);
        game.settings_bytes = sample_game_settings();
        assert_eq!(SystemInfo::from_game_dat(&game).font_mode, FontMode::Smooth);
        for (byte, mode) in [
            (1, FontMode::OneBit),
            (2, FontMode::Retro),
            (3, FontMode::Smooth),
        ] {
            game.settings_bytes[14] = byte;
            assert_eq!(SystemInfo::from_game_dat(&game).font_mode, mode);
        }
        assert!(FontMode::Smooth.is_smooth());
        assert!(!FontMode::OneBit.is_smooth() && !FontMode::Retro.is_smooth());
        assert_eq!(SystemInfo::default().font_mode, FontMode::Smooth);
    }

    #[test]
    fn the_frame_step_is_60_over_the_frames_a_second() {
        // `60 / fps`, byte 4 read as an `i8`, 1 below
        // 1 (`jl` keeps `ecx = 1`).
        assert_eq!([60, 30, 20, 15, 1, 0].map(frame_step), [1, 2, 3, 4, 60, 60]);
        assert_eq!(frame_step(200), 60, "-56 as an i8");
        // Game.exe's 0 above 60 is kept at 1.
        assert_eq!(frame_step(120), 1);
        let mut game = sample_game();
        game.fps = 30;
        assert_eq!(SystemInfo::from_game_dat(&game).frame_step, 2);
        assert_eq!(SystemInfo::default().frame_step, 1);
    }

    #[test]
    fn the_choice_window_reads_key_input_from_version_3_63() {
        let at = |adjusted_version| SystemInfo {
            adjusted_version,
            ..SystemInfo::default()
        };
        assert!(at(10_000).choice_reads_key_input(), "the Sample Game's");
        assert!(at(363).choice_reads_key_input());
        assert!(!at(362).choice_reads_key_input());
    }

    /// The Sample Game's 41 settings bytes (byte 35 is 1).
    fn sample_game_settings() -> Vec<u8> {
        vec![
            16, 8, 8, 1, 60, 1, 1, 3, 0, 1, 0, 3, 5, 0, 0, 4, 4, 5, 0, 0, 1, 1, 1, 0, 1, 1, 1, 1,
            1, 1, 1, 1, 1, 1, 0, 1, 3, 1, 1, 0, 1,
        ]
    }

    #[test]
    fn the_choice_separation_is_settings_byte_12_or_6() {
        // The Sample Game's byte 12 is 5; a Game.dat without it keeps 6.
        let mut game = sample_game();
        game.settings_bytes = sample_game_settings();
        let info = SystemInfo::from_game_dat(&game);
        assert_eq!(info.choice_separation(), 5);
        assert_eq!(
            SystemInfo::from_game_dat(&sample_game()).choice_separation(),
            6
        );
        assert_eq!(SystemInfo::default().choice_separation(), 6);
        // System variable 159 reads it, and events cannot write it.
        let mut vars = VariableStore::new();
        info.apply(&mut vars);
        let raw = 9_000_000 + SYSTEM_CHOICE_SEPARATION.cast_signed();
        assert_eq!(vars.get_int(SCOPE, raw), 5);
        assert!(!vars.set_int(SCOPE, raw, 7), "159 is read-only");
    }

    #[test]
    fn window_defaults_follow_the_screen_in_the_sample_game() {
        let mut game = sample_game();
        game.settings_bytes = sample_game_settings();
        let info = SystemInfo::from_game_dat(&game);
        assert!(!info.legacy_windows);
        // 320 / 2, trunc(240 × 4.3 / 15) = trunc(68.8), 240 / 30.
        assert_eq!(
            info.window_defaults(),
            [
                (1, -1),
                (2, -1),
                (3, -1),
                (4, -1),
                (5, 160),
                (6, 68),
                (8, 12),
                (9, 120),
                (14, 1),
                (26, 8),
                (27, 8),
                (125, 5),
            ]
        );
        assert_eq!(info.choice_center(), (160, 48));
        let mut vars = VariableStore::new();
        info.apply_window_defaults(&mut vars);
        assert_eq!(vars.get_int(SCOPE, 9_000_002), -1);
        assert_eq!(vars.get_int(SCOPE, 9_000_026), 8);
        assert!(vars.set_int(SCOPE, 9_000_026, 3), "events may change them");
    }

    #[test]
    fn apply_sets_the_movement_direction_count_for_common_event_40() {
        // System variable 155, "[RO] Character Movement Direction (4/8)":
        // Game.dat settings byte 2. CE 40 builds `<<FIND_PATH_DIR\cself[53]..>>`
        // from it, so 0 would answer nothing.
        for directions in [4, 8] {
            let info = SystemInfo {
                character_settings: CharacterSettings {
                    directions,
                    ..CharacterSettings::default()
                },
                ..SystemInfo::default()
            };
            let mut vars = VariableStore::new();
            info.apply(&mut vars);
            assert_eq!(vars.get_int(SCOPE, 9_000_155), i32::from(directions));
        }
        assert!(
            !VariableStore::new().set_int(SCOPE, 9_000_155, 8),
            "read-only"
        );
    }

    #[test]
    fn apply_sets_the_tile_size_mode_and_the_master_volumes() {
        // The v2 game v2.02: system variable 84 reads 0 for 16
        // pixel tiles, 1 for 32 and 2 otherwise; its setup starts the
        // master volumes 100..=102 (BGM, BGS, SE) at 100.
        let applied = |tile_size: i32| {
            let info = SystemInfo {
                tile_size,
                ..SystemInfo::default()
            };
            let mut vars = VariableStore::new();
            info.apply(&mut vars);
            vars
        };
        for (tile_size, mode) in [(16, 0), (32, 1), (40, 2)] {
            assert_eq!(applied(tile_size).get_int(SCOPE, 9_000_084), mode);
        }
        let vars = applied(16);
        for n in 100..=102 {
            assert_eq!(vars.get_int(SCOPE, 9_000_000 + n), 100, "variable {n}");
        }
    }

    #[test]
    fn font_thickness_defaults_to_5() {
        //
        let info = SystemInfo::default();
        assert!(info.window_defaults().contains(&(SYSTEM_FONT_THICKNESS, 5)));
        let mut vars = VariableStore::new();
        info.apply_window_defaults(&mut vars);
        assert_eq!(vars.get_int(SCOPE, 9_000_125), 5);
    }

    #[test]
    fn the_choice_center_is_170_in_the_legacy_branch_whatever_settings_byte_35_says() {
        // The legacy branch loads 0xAA
        // (170) for any other value; only 1 centers at height / 5. The cell
        // is the target's flag, not the file's byte: the UTF-8 3.x game's byte is 1 and
        // its cell 0.
        let mut game = sample_game();
        game.settings_bytes = sample_game_settings();
        assert_eq!(game.settings_bytes[35], 1);
        let screen = SystemInfo::from_game_dat(&game);
        assert_eq!(screen.choice_center(), (160, 48));
        let info = screen.with_legacy_windows(true);
        assert_eq!(info.choice_center(), (160, 85));
        assert_eq!(info.window_defaults()[4..6], [(5, 160), (6, 68)]);
        // The file's byte 0 changes nothing.
        game.settings_bytes[35] = 0;
        assert_eq!(SystemInfo::from_game_dat(&game).choice_center(), (160, 48));
        // The height part is divided by the draw multiplier, not variable
        // 119: 85 logical for a game of up to 320 x 240 (drawn at 2x), 170
        // for a larger one at multiplier 1.
        assert_eq!(info.draw_multiplier(), 2);
        assert_eq!(info.resolution_multiplier, 1);
        assert_eq!(info.choice_center().1, 85);
        let larger = SystemInfo {
            screen_width: 640,
            screen_height: 480,
            ..info
        };
        assert_eq!(larger.choice_center().1, 170);
        let multiplied = SystemInfo {
            resolution_multiplier: 2,
            ..larger
        };
        assert_eq!(multiplied.choice_center().1, 85);
    }

    #[test]
    fn v300_utf8_draws_at_2x_so_its_legacy_margin_is_7_and_its_choice_center_85() {
        // Tile 16, the legacy branch, a 320 x 240 world drawn at 2x while
        // variable 119 stays 1.
        let v300_utf8 = SystemInfo {
            screen_width: 320,
            screen_height: 240,
            tile_size: 16,
            legacy_windows: true,
            ..SystemInfo::default()
        };
        assert_eq!(v300_utf8.resolution_multiplier, 1);
        assert_eq!(v300_utf8.draw_multiplier(), 2);
        assert_eq!(v300_utf8.window_defaults()[9..11], [(26, 7), (27, 7)]);
        assert_eq!(v300_utf8.choice_center(), (160, 85));
        // The screen branch is unchanged.
        let screen = SystemInfo {
            legacy_windows: false,
            ..v300_utf8
        };
        assert_eq!(screen.window_defaults()[9..11], [(26, 8), (27, 8)]);
        assert_eq!(screen.choice_center(), (160, 48));
    }

    #[test]
    fn a_short_settings_vector_takes_the_tile_branch() {
        // The v2 game's vector is 21 bytes, v2.24's 22: no byte 35, and the
        // unconfirmed executables kept laying their windows out from the tile
        // size. The picture order and the line spacing stay as they were.
        let game_with = |len: usize| {
            let mut game = sample_game();
            game.settings_bytes = sample_game_settings();
            game.settings_bytes.resize(len, 0);
            game
        };
        for len in [21, 22, 35] {
            let info = SystemInfo::from_game_dat(&game_with(len));
            assert!(info.short_settings, "{len} bytes");
            assert!(!info.legacy_windows, "{len} bytes");
            assert!(info.windows_use_tile_branch(), "{len} bytes");
            assert_eq!(info.line_spacing, LineSpacing::Fixed, "{len} bytes");
            // Tile 16 on a 320 x 240 screen: icon (160, 68.8 -> 68) as the
            // tile branch gives, margins 14 and center (160, 170) divided
            // by variable 119, as before the branch followed the target.
            assert_eq!(info.window_defaults()[4..6], [(5, 160), (6, 68)], "{len}");
            assert_eq!(info.window_defaults()[9..11], [(26, 14), (27, 14)], "{len}");
            assert_eq!(info.choice_center(), (160, 170), "{len} bytes");
        }
        // 41 bytes (the Sample Game's) and 36 (byte 35 present): screen.
        for len in [36, 41] {
            let info = SystemInfo::from_game_dat(&game_with(len));
            assert!(!info.short_settings, "{len} bytes");
            assert!(!info.windows_use_tile_branch(), "{len} bytes");
            assert_eq!(info.window_defaults()[9..11], [(26, 8), (27, 8)], "{len}");
            assert_eq!(info.choice_center(), (160, 48), "{len} bytes");
        }
        // The UTF-8 3.x game's flag is still the legacy branch, whatever the length.
        let v300_utf8 = SystemInfo::from_game_dat(&game_with(41)).with_legacy_windows(true);
        assert!(v300_utf8.windows_use_tile_branch());
        assert_eq!(v300_utf8.choice_center(), (160, 85));
        let short = SystemInfo::from_game_dat(&game_with(21)).with_legacy_windows(true);
        assert_eq!(short.choice_center(), (160, 85));
        // No Game.dat: the executable's own initial cell, the screen branch.
        let none = SystemInfo::default();
        assert!(!none.short_settings && !none.windows_use_tile_branch());
        assert_eq!(none.choice_center(), (320, 96));
    }

    #[test]
    fn window_defaults_follow_the_tile_size_otherwise() {
        let info = SystemInfo {
            screen_width: 640,
            screen_height: 480,
            tile_size: 32,
            legacy_windows: true,
            ..SystemInfo::default()
        };
        let defaults = info.window_defaults();
        // 10 × 32, trunc(32 × 4.3) = trunc(137.6), 14.
        assert_eq!(
            defaults[4..],
            [
                (5, 320),
                (6, 137),
                (8, 22),
                (9, 120),
                (14, 1),
                (26, 14),
                (27, 14),
                (125, 5)
            ]
        );
        assert_eq!(info.choice_center(), (320, 170));
        let old = SystemInfo {
            adjusted_version: 229,
            ..info
        };
        assert_eq!(old.window_defaults()[9..11], [(26, -999), (27, -999)]);
    }

    #[test]
    fn the_base_font_size_follows_the_screen_width() {
        // width >= 800 is 28, >= 640 is 22, else 12;
        // the width is the physical one divided by the multiplier.
        let size = |width| {
            let info = SystemInfo {
                screen_width: width,
                ..SystemInfo::default()
            };
            let defaults = info.window_defaults();
            defaults
                .iter()
                .find(|&&(n, _)| n == SYSTEM_BASE_FONT_SIZE)
                .map(|&(_, value)| value)
        };
        assert_eq!(size(320), Some(12));
        assert_eq!(size(639), Some(12));
        assert_eq!(size(640), Some(22));
        assert_eq!(size(799), Some(22));
        assert_eq!(size(800), Some(28));
    }

    #[test]
    fn settings_that_stop_short_of_byte_39_play_volume_zero_at_full() {
        // A v2 `Game.dat` (21 or 22 settings bytes) has no such byte: its volume 0 is full.
        for len in [10, 21, 22, 39] {
            let info = SystemInfo::from_game_dat(&game_dat(vec![0; len], Vec::new()));
            assert!(info.zero_volume_is_full, "{len} settings bytes");
        }
        // With the byte present, it decides.
        for (byte, expected) in [(0, false), (1, true)] {
            let mut settings = vec![0; 40];
            settings[SETTING_ZERO_VOLUME_IS_FULL] = byte;
            let info = SystemInfo::from_game_dat(&game_dat(settings, Vec::new()));
            assert_eq!(info.zero_volume_is_full, expected, "byte {byte}");
        }
    }

    #[test]
    fn short_game_dat_keeps_game_exe_defaults() {
        let info = SystemInfo::from_game_dat(&game_dat(Vec::new(), vec![0; 16]));
        assert_eq!(info.adjusted_version, 0);
        assert_eq!((info.screen_width, info.screen_height), (320, 240));
        assert_eq!(info.tile_size, 32);
        assert_eq!((info.movement_unit, info.hero_full_hitbox), (0, false));
    }

    #[test]
    fn v2_game_dat_screen_comes_from_the_parsers_tile_size_fallback() {
        // v2.0x files have no resolution words; the parser derives the screen
        // from the tile size and the system variables follow.
        let mut game = game_dat(vec![40], vec![0; 16]);
        (game.resolution_width, game.resolution_height) = (800, 600);
        let info = SystemInfo::from_game_dat(&game);
        assert_eq!((info.screen_width, info.screen_height), (800, 600));
        assert_eq!(info.tile_size, 40);
    }

    #[test]
    fn v2_0x_games_take_the_legacy_choice_window() {
        // The 2.0x `Game.dat` footer (`0xC2`) marks the v2 game, whose
        // adjusted version word is 10000 all the same; the Sample Game and
        // an adjusted version below 2.30 are told apart as well.
        let mut v200 = game_dat(vec![32], vec![0; 16]);
        v200.footer_byte = V2_GAME_DAT_FOOTER;
        v200.words[15] = 10_000;
        assert!(SystemInfo::from_game_dat(&v200).legacy_choice_window);
        assert!(!SystemInfo::from_game_dat(&sample_game()).legacy_choice_window);
        let mut words = vec![0; 18];
        words[15] = 229;
        assert!(SystemInfo::from_game_dat(&game_dat(vec![16], words)).legacy_choice_window);
    }

    #[test]
    fn words_and_settings_read_as_signed() {
        let mut words = vec![0; 18];
        words[15] = 0xFFFF;
        let info = SystemInfo::from_game_dat(&game_dat(vec![0xF0], words));
        assert_eq!((info.adjusted_version, info.tile_size), (-1, -16));
    }

    #[test]
    fn events_cannot_overwrite_them() {
        let mut vars = VariableStore::new();
        SystemInfo::from_game_dat(&sample_game()).apply(&mut vars);
        for (n, value) in [
            (111, 1),
            (112, 0),
            (114, 10_000),
            (115, 369),
            (116, 320),
            (156, 0),
        ] {
            let raw = 9_000_000 + n;
            assert_eq!(vars.get_int(SCOPE, raw), value, "sys {n}");
            assert!(!vars.set_int(SCOPE, raw, 7), "sys {n} is read-only");
            assert_eq!(vars.get_int(SCOPE, raw), value, "sys {n} unchanged");
        }
        assert_eq!(vars.get_int(SCOPE, 9_000_117), 240);
        assert_eq!(vars.get_int(SCOPE, 9_000_118), 16);
        assert_eq!(vars.get_int(SCOPE, 9_000_119), 1);
        assert!(vars.set_int(SCOPE, 9_000_120, 1), "120 is writable");
        assert!(vars.set_int(SCOPE, 9_000_013, 1), "13 is writable");
    }

    #[test]
    fn the_title_bar_template_replaces_its_tags() {
        assert_eq!(
            title_bar("<TITLE> - <TITLE_PLUS><SOFT>", "Game", "v1.2", false),
            "Game - v1.2"
        );
        assert_eq!(
            title_bar("<SOFT><TITLE>", "Game", "", true),
            "【ソフトウェア】Game"
        );
        // Other angle brackets stay, a replaced title is not expanded again,
        // and a template without tags is the title.
        assert_eq!(
            title_bar("a < b <X> <TITLE", "G", "P", false),
            "a < b <X> <TITLE"
        );
        assert_eq!(
            title_bar("<TITLE><TITLE>", "<SOFT>", "", true),
            "<SOFT><SOFT>"
        );
        assert_eq!(title_bar("Plain", "Game", "Plus", false), "Plain");
        assert_eq!(title_bar("", "Game", "Plus", false), "");
    }
}
