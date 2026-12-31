//! The editor-era capability table.
//!
//! Games built by older WOLF RPG Editor versions expect older `Game.exe` behaviour. Each of those
//! historical differences is one `bool` of [`CompatProfile`], derived once from the `Game.dat`
//! adjusted version and footer byte ([`CompatProfile::from_adjusted_version`], called by
//! [`crate::SystemInfo::from_game_dat`]) and read by the subsystems that carry the quirk. No other
//! module compares a raw adjusted version against a threshold, so every gate lives in this file.
//! The few gates the data cannot decide come from the game's executable
//! ([`CompatProfile::with_executable`]).

use wolf_parsers::ExeVersion;

use crate::system_info::{
    CHOICE_KEY_INPUT_VERSION, CHOICE_MARGIN_VERSION, ERASE_HALTS_ROUTE_VERSION,
    FIND_PATH_LOOP_VERSION, LATEST_ADJUSTED_VERSION, V2_GAME_DAT_FOOTER, V230_GAME_DAT_FOOTER,
};

/// The adjusted version below which the v2 tile passability slots are shifted
/// ([`CompatProfile::shift_v2_tile_passability_slots`]).
pub const SLOT_SHIFT_VERSION: i32 = 230;

/// The adjusted version from which a 0-frame Erase resets a slot's effects
/// ([`CompatProfile::erase_resets_effects`]).
pub const ERASE_RESETS_EFFECTS_VERSION: i32 = 330;

/// The adjusted version from which a picture move neither reads the link
/// nor drops it ([`CompatProfile::picture_move_preserves_link`]): the oldest
/// version whose players are known to behave so. Older 3.x versions are
/// unread and keep the header's link.
pub const PRESERVE_MOVE_LINK_VERSION: i32 = 325;

/// The adjusted version (`Game.dat` version `0x16c`) from which command 124's picture mouse hover
/// leaves the right and bottom edges out ([`CompatProfile::picture_hover_excludes_far_edges`]).
pub const PICTURE_HOVER_EXCLUSIVE_VERSION: i32 = 364;

/// The adjusted version (Ver 3.40) from which command 250's read of a `-3` name that is missing
/// writes `-1` to a number variable ([`CompatProfile::missing_name_reads_minus_one`]).
pub const MISSING_NAME_READ_VERSION: i32 = 340;

/// The adjusted version (Ver 3.40) from which command 124 reads `-1` from a picture slot a
/// 0-frame Erase emptied ([`CompatProfile::erased_picture_reads_minus_one`]).
pub const ERASED_PICTURE_READS_MINUS_ONE_VERSION: i32 = 340;

/// The adjusted version (Ver 3.50) from which command 121 knows the combine operators 7..=9
/// (or, xor, shift) and assignment 12 (square root)
/// ([`CompatProfile::variable_bit_operators_and_sqrt`]), command 112 the string operators
/// 4..=6 ([`CompatProfile::string_condition_extended_operators`]), and a command 150 Show over a
/// shown picture always keeps its motion ([`CompatProfile::picture_show_preserves_motion`]).
pub const VER_350_OPERATORS_VERSION: i32 = 350;

/// The adjusted version (Ver 2.22) from which system variables 116 / 117 read the screen's
/// width and height ([`CompatProfile::screen_size_sysvars_enabled`]).
pub const SCREEN_SIZE_SYSVARS_VERSION: i32 = 222;

/// The adjusted version (Ver 3.671) from which command 122 knows Regex Extract (Single Entry)
/// `0x40600` ([`CompatProfile::regex_extract_one_enabled`]).
pub const REGEX_EXTRACT_ONE_VERSION: i32 = 367;

/// The adjusted version (Ver 3.00) from which a file picture's cell pattern below 0 or past the
/// last cell shows the last cell ([`CompatProfile::picture_pattern_last_cell`]). The boundary is
/// assumed: 2.00 and a 2018 2.x build draw nothing for a negative one, 3.273 and later show the
/// last cell, and nothing between is confirmed.
pub const PICTURE_PATTERN_LAST_CELL_VERSION: i32 = 300;

/// The adjusted version (Ver 3.06) from which a negative-ID picture takes the darkening part of
/// the screen's color tone ([`CompatProfile::negative_picture_screen_tone`]).
pub const NEGATIVE_PICTURE_SCREEN_TONE_VERSION: i32 = 306;

/// The adjusted version (Ver 3.00) from which a tileset has 32 autotile slots instead of 16
/// ([`CompatProfile::extended_autotile_slots`]).
pub const EXTENDED_AUTOTILE_SLOTS_VERSION: i32 = 300;
/// The adjusted version (Ver 3.00) from which data without a known executable places a picture's
/// box with whole-pixel offsets instead of fractional edges ([`CompatProfile::picture_box`]).
pub const INTEGER_PICTURE_BOX_VERSION: i32 = 300;

/// The adjusted version from which data without a known executable drops part of a
/// `\sp[n]`'s overshoot ([`CompatProfile::inline_speed_overshoot`]).
pub const SPEED_DELTA_CLAMP_VERSION: i32 = 327;

/// The adjusted version from which data without a known executable drops all of it.
pub const SPEED_SAVED_POSITION_VERSION: i32 = 360;

/// The first v3 executable build (3.273) that drops part of a `\sp[n]`'s overshoot.
pub const SPEED_DELTA_CLAMP_FIRST_BUILD: u16 = 273;

/// The first v3 executable build (3.739) that wraps a map edge only on a looping axis and
/// reads command 124's effect option.
pub const EVENT_EDGE_FIX_BUILD: u16 = 739;
/// Data saved by an editor before this word may run on a build older than
/// [`EVENT_EDGE_FIX_BUILD`]; 3.736 and 3.740 both write it, so without a readable executable
/// it counts as the newer one.
pub const EVENT_EDGE_FIX_VERSION: i32 = 373;
/// `Game.dat` version from which command 124's passability reads can take an event's feet
/// row ([`CompatProfile::passability_feet_row`]).
pub const FEET_ROW_VERSION: i32 = 340;
/// The first v3 executable build (3.553) that takes it; before, an event without "1x1
/// Hitbox" was in the way on its head row.
pub const FEET_ROW_FIRST_BUILD: u16 = 553;
/// The first v3 executable build (3.736) with command 124's character fields 31 and 32.
pub const DIRECTION_ABOVE_FIRST_BUILD: u16 = 736;
/// `Game.dat` version from which real-number results snap to the next whole number.
pub const REAL_SNAP_VERSION: i32 = 369;
/// The v3 executable builds whose real-number results can flip their sign: 3.694 up to
/// 3.739.
pub const REAL_SNAP_FIRST_BUILD: u16 = 694;
/// The build (3.740) that limits a real-number result before snapping it.
pub const REAL_FLIP_FIX_BUILD: u16 = 740;

/// The first v3 executable build (3.600) that drops all of it.
pub const SPEED_SAVED_POSITION_FIRST_BUILD: u16 = 600;

/// The first v3 executable build (3.207) that places a picture's box with whole-pixel offsets.
pub const INTEGER_OFFSETS_FIRST_BUILD: u16 = 207;

/// The first v3 executable build (3.689) after those that places it with fractional edges again.
pub const FLOAT_TRUNCATE_FIRST_BUILD: u16 = 689;
/// First 3.x build whose events replace fonts through system strings.
pub const FONT_SLOT_STRINGS_FIRST_BUILD: u16 = 693;

crate::savestate::codec::persist_enum!(InlineSpeedOvershoot {
    0 => None {},
    1 => DeltaClamp {},
    2 => SavedPosMap {},
});

/// What the typewriter does, at a `\\sp[n]`, with what its position had run past the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InlineSpeedOvershoot {
    /// Before 3.273: it stays.
    None,
    /// 3.273 to 3.396: the draw that changes the speed drops at most one frame's worth of the
    /// speed difference.
    DeltaClamp,
    /// 3.600 on: everything past the position first seen at the code is dropped for good,
    /// each code replacing what the one before it dropped.
    #[default]
    SavedPosMap,
}

/// How the box of a stretched file picture anchored at its center or a corner is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PictureBox {
    /// Each edge is worked out in fractions of a pixel and rounded down.
    FloatFloor,
    /// The near edge is truncated in frame pixels, the far edge truncated from that plus the
    /// length, and both are then multiplied by the resolution multiplier.
    FrameTruncate,
    /// Each edge is worked out in fractions of a pixel, multiplied by the resolution multiplier
    /// and then truncated toward zero.
    FloatTruncate,
    /// The zoomed size is truncated first and the box placed by whole halves of it.
    #[default]
    IntegerOffsets,
}
/// The adjusted version from which a common event's map event self variables follow the hero
/// ([`CompatProfile::common_events_follow_map`]). `Game.dat` cannot tell Ver 3.11 from Ver 3.30
/// (both ship 329), so only newer data takes the new rule without an executable.
pub const SELF_VARS_FOLLOW_MAP_VERSION: i32 = 330;

/// The first v3 executable build (3.170) with [`CompatProfile::common_events_follow_map`].
pub const SELF_VARS_FOLLOW_MAP_FIRST_BUILD: u16 = 170;

/// First `adjusted_version` whose text reads `\wE[n]` as a border width: v2.24 and v2.2961 show it
/// as text, v3.05 reads it (measured in Game.exe).
pub const BORDER_WIDTH_CODE_VERSION: i32 = 300;

/// First `adjusted_version` (2.20) whose bordered ASCII space is two pixels wider: the builds
/// from v2.20b on add a literal 2, not the presentation scale. The builds before v2.20 (their
/// data reads as 2.29) keep the scale ([`CompatProfile::with_executable`]).
pub const BORDERED_SPACE_TWO_PX_VERSION: i32 = 220;

/// `\ay[n]` also resets the line's height so far from this version (2.20) on.
pub const AY_RESETS_LINE_HEIGHT_VERSION: i32 = 220;

/// First `adjusted_version` (2.264) whose ruby code reaching the end of its message draws the
/// message's last character. The executables up to v2.24 stop before it.
pub const RUBY_WHOLE_MESSAGE_VERSION: i32 = 226;

/// Below this version (3.66) a line holding nothing takes no line spacing.
pub const EMPTY_LINE_SPACING_VERSION: i32 = 366;

/// First `adjusted_version` (3.66) whose `\ay[n]` and `\my[n]` record the line before they move
/// the pen, on an executable that knows the rule ([`CompatProfile::pen_y_records_before_move`]).
pub const PEN_Y_RECORDS_BEFORE_MOVE_VERSION: i32 = 366;

/// First Ver 3 build seen with that order: 3.666 and earlier record after the move whatever the
/// data says.
pub const PEN_Y_RECORDS_BEFORE_MOVE_FIRST_BUILD: u16 = 678;

/// First `adjusted_version` (3.34) whose stand-in for a font name the host does not know is the
/// UI face rather than the fixed-pitch Japanese one. Below it the runtime hands the name to GDI
/// with a fixed-pitch request, as a 3.27 game shows; the data of 3.34 is the oldest seen to take
/// the UI face.
pub const UI_FONT_STAND_IN_VERSION: i32 = 334;

/// First build (3.206) of the 3.x runtime confirmed to give every sub-font the game leaves empty
/// the UI font of the data's language ([`CompatProfile::empty_sub_font_default`]). The 2.x builds
/// were not confirmed.
pub const EMPTY_SUB_FONT_DEFAULT_FIRST_BUILD: u16 = 206;

/// The language a game's data names when its settings do not (the runtime's own default,
/// Japanese).
pub const DEFAULT_FONT_LANGUAGE: u8 = 1;

/// First `adjusted_version` whose command 124 "Moving?" field also counts the grace window after
/// a character's last movement ([`CompatProfile::moving_grace_window`]).
pub const MOVING_GRACE_VERSION: i32 = 331;

/// First `adjusted_version` whose hero runs the player-touch check on the target of a step only
/// when the step is refused ([`CompatProfile::touch_checks_every_step`]).
pub const TOUCH_ON_REFUSED_STEP_VERSION: i32 = 326;

/// First `adjusted_version` (3.63) whose runtime holds a file or window picture's texture
/// premultiplied by its alpha ([`CompatProfile::pma_picture_textures`]). The build is
/// [`PMA_PICTURE_FIRST_BUILD`]: Ver 3.631 is the earliest executable seen with it, 3.396 and
/// every earlier one has none.
pub const PMA_PICTURE_VERSION: i32 = 363;

/// First `adjusted_version` (Ver 3) of a runtime whose nearest-pixel stretches read the texel under
/// each destination pixel's centre ([`CompatProfile::nearest_pixel_centre`]); the Ver 2 runtimes read
/// the texel at the pixel's corner.
pub const NEAREST_PIXEL_CENTRE_VERSION: i32 = 300;

/// First Ver 3 build of the executable whose picture textures are premultiplied
/// ([`CompatProfile::pma_picture_textures`]).
pub const PMA_PICTURE_FIRST_BUILD: u16 = 631;

/// The highest command 124 picture field of the latest era.
pub const LATEST_PICTURE_INFO_MAX_FIELD: i32 = 35;

/// [`CompatProfile::picture_info_max_field`] for `adjusted_version`: Ver 2.264 added fields
/// 21..=22, Ver 3.00 23..=24 and Ver 3.50 25..=35.
const fn picture_info_max_field(adjusted_version: i32) -> i32 {
    if adjusted_version < 226 {
        20
    } else if adjusted_version < 300 {
        22
    } else if adjusted_version < VER_350_OPERATORS_VERSION {
        24
    } else {
        LATEST_PICTURE_INFO_MAX_FIELD
    }
}

/// The adjusted version (Ver 3.73) from which command 121's real-number angle (assignment 9)
/// truncates `θ + 3600` ([`CompatProfile::real_angle_adds_full_turn`]). Confirmed on 3.736; 3.691
/// still has the integer formula, so the gate sits with [`FIND_PATH_LOOP_VERSION`].
pub const REAL_ANGLE_FULL_TURN_VERSION: i32 = FIND_PATH_LOOP_VERSION;

/// Which historical `Game.exe` behaviours a game's data expects.
///
/// Most fields are `true` for the newer behaviour; the three that name a legacy quirk
/// ([`Self::shift_v2_tile_passability_slots`], [`Self::basic_keys_follow_key_input`] and
/// [`Self::message_showing_is_sampled`]) are `true` for old data. [`Self::default`] is
/// [`Self::latest`]: every gate open, no legacy workaround active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a capability table: one independent confirmed gate per field"
)]
pub struct CompatProfile {
    /// An event half a step off the edge of a map is also in the way across it on a side
    /// that does not loop: every 3.x build before [`EVENT_EDGE_FIX_VERSION`].
    pub event_edges_wrap_every_side: bool,
    /// Command 124's passability reads take a solid event as two half tiles wide, from its
    /// position and the half tile before it: every 3.x build. Otherwise they compare its
    /// exact position.
    pub passability_footprint: bool,
    /// A map tile numbered past the end of its tile set is no wall of its own
    /// ([`wolf_parsers::WolfTileSet::past_end_passes`]): the 2.x
    /// builds. 3.x takes it for a wall on every side.
    pub tiles_past_set_open: bool,
    /// In those reads an event without "1x1 Hitbox" takes the row at its feet
    /// ([`FEET_ROW_VERSION`], build [`FEET_ROW_FIRST_BUILD`]); before, the row at its
    /// position.
    pub passability_feet_row: bool,
    /// Command 124 has the character fields 31 and 32 (3.736).
    pub direction_above_fields: bool,
    /// Command 124 reads "get the value without effect correction" (3.739); a runtime known
    /// to be older ignores it.
    pub info_effect_option: bool,
    /// A real-number result within a billionth of the next whole number is that number
    /// ([`REAL_SNAP_VERSION`]).
    pub real_results_snap: bool,
    /// Such a result beyond the 32-bit range comes out with its sign flipped, as 3.694 to
    /// 3.739 compute it.
    pub real_results_flip: bool,
    /// The map event self variables a common event reads and writes are those of the map shown
    /// now ([`SELF_VARS_FOLLOW_MAP_VERSION`], or the executable's build from
    /// [`SELF_VARS_FOLLOW_MAP_FIRST_BUILD`]); before, those of the map shown when that common
    /// event was entered. A map event's always stay on the map it started on.
    pub common_events_follow_map: bool,
    /// Command 173 (Erase Event) also stops the erased event's forced route
    /// (Ver 3.692, [`ERASE_HALTS_ROUTE_VERSION`]; below it the route plays on).
    pub erase_halts_move_route: bool,
    /// A 0-frame picture Erase resets the slot's effects
    /// ([`ERASE_RESETS_EFFECTS_VERSION`]); below it the effects are kept for a Show of the same
    /// ID in the same frame.
    pub erase_resets_effects: bool,
    /// A picture move neither reads the link nor drops it
    /// ([`PRESERVE_MOVE_LINK_VERSION`]).
    pub picture_move_preserves_link: bool,
    /// Command 124's picture mouse hover leaves a picture's right and bottom edges out
    /// ([`PICTURE_HOVER_EXCLUSIVE_VERSION`]); below it they are on the picture.
    pub picture_hover_excludes_far_edges: bool,
    /// `FIND_PATH_DIR` without a loop key follows the map's loop (Ver 3.730,
    /// [`FIND_PATH_LOOP_VERSION`]); below it the plan never loops.
    pub find_path_defaults_to_map_loop: bool,
    /// The tileset's passability flags of command 240 sit in the v2 slot order
    /// (adjusted version below [`SLOT_SHIFT_VERSION`]).
    pub shift_v2_tile_passability_slots: bool,
    /// The choice window has margins (system variables 26 / 27): adjusted version from
    /// [`CHOICE_MARGIN_VERSION`] and a footer other than [`V2_GAME_DAT_FOOTER`]; the negation
    /// of the legacy choice window ([`crate::SystemInfo::legacy_choice_window`]).
    pub choice_margins_enabled: bool,
    /// The choice window lets through only the keys command 126 leaves enabled
    /// ([`CHOICE_KEY_INPUT_VERSION`]); below it every key moves and answers it.
    pub choice_reads_key_input: bool,
    /// The confirm, cancel and sub keys follow command 126's "Key Input" table at the source, for
    /// every reader (legacy data).
    pub basic_keys_follow_key_input: bool,
    /// The message window writes system variable 12 from its open flag as sampled at the start
    /// of its update (legacy data).
    pub message_showing_is_sampled: bool,
    /// Command 250's read of a `-3` (`DB_NAME`) index by a name no row, field or type has writes
    /// `-1` to a number variable ([`MISSING_NAME_READ_VERSION`]); below it the variable is left.
    pub missing_name_reads_minus_one: bool,
    /// Command 124 reads `-1` from a picture slot a 0-frame Erase emptied
    /// ([`ERASED_PICTURE_READS_MINUS_ONE_VERSION`]); below it the slot keeps its last geometry and
    /// the read returns it (the "in use" and mouse hover fields still read 0).
    pub erased_picture_reads_minus_one: bool,
    /// Command 121 knows the combine operators 7..=9 (or, xor, shift) and assignment 12 (square
    /// root) ([`VER_350_OPERATORS_VERSION`]). Below it a combine of 7..=9 is past the table (as
    /// 15 is) and an assignment of 12 leaves the destination as it is.
    pub variable_bit_operators_and_sqrt: bool,
    /// Command 112 knows the string operators 4..=6 (does not contain, ends with, regular
    /// expression) ([`VER_350_OPERATORS_VERSION`]); below it they never hold.
    pub string_condition_extended_operators: bool,
    /// Command 121's real-number angle (assignment 9) is `trunc(θ + 3600) % 3600` for `θ` the
    /// angle in tenths of a degree ([`REAL_ANGLE_FULL_TURN_VERSION`]); below it, and for integers
    /// in every era, it is `(3600 - trunc(-θ)) % 3600`, one tenth higher for most negative `θ`.
    pub real_angle_adds_full_turn: bool,
    /// System variables 116 / 117 read the screen's width and height
    /// ([`SCREEN_SIZE_SYSVARS_VERSION`]); below it they read 0 (the engine still uses the real
    /// screen size, [`crate::VariableStore::screen_size`]).
    pub screen_size_sysvars_enabled: bool,
    /// Command 122 knows Cut Source Up To `0x40300`, Regex Replace `0x40400` and Regex Extract
    /// `0x40500`, and commands 255 and 257 (`TempDB`) run ([`VER_350_OPERATORS_VERSION`]); below
    /// it they are unknown operations and change nothing.
    pub string_cut_regex_and_temp_db_enabled: bool,
    /// A command 150 Show over a shown picture goes on from where its motion is, whatever the
    /// new source (Picture Behavior Ver 2, [`VER_350_OPERATORS_VERSION`]). Below it (Ver 1), a
    /// Show of a text picture or of another source over a picture that is not fading out
    /// keeps the picture and its target, but its transition starts as a new picture's does
    /// ([`crate::picture::Pictures::set_show_preserves_motion`]).
    pub picture_show_preserves_motion: bool,
    /// Command 124 reads the topmost picture at a screen pixel (map-position sub-modes `0x9c`
    /// and `0x9d`, [`VER_350_OPERATORS_VERSION`]); below it nothing is written.
    pub picture_at_pixel_reads: bool,
    /// Command 122 knows Regex Extract (Single Entry) `0x40600`
    /// ([`REGEX_EXTRACT_ONE_VERSION`]); below it the operation changes nothing.
    pub regex_extract_one_enabled: bool,
    /// A negative-ID picture, drawn inside the map scene, takes the darkening part of the
    /// screen's color tone (`min(255 + offset, 255)` per channel)
    /// ([`NEGATIVE_PICTURE_SCREEN_TONE_VERSION`]); below it the picture is not darkened. The
    /// brightening is added over the whole scene in every era. A positive-ID picture never takes the tone in any era.
    pub negative_picture_screen_tone: bool,
    /// A file picture's cell pattern below 0 or past the last cell shows the last cell
    /// ([`PICTURE_PATTERN_LAST_CELL_VERSION`], an assumed boundary). Below it a negative pattern
    /// draws nothing. Pattern 0 draws nothing in every era.
    pub picture_pattern_last_cell: bool,
    /// A tileset has 32 autotile slots ([`EXTENDED_AUTOTILE_SLOTS_VERSION`]); below it 16. Command
    /// 124's tile slot readback and command 242's chip numbers shift base tiles past them.
    pub extended_autotile_slots: bool,
    /// `\wE[n]` sets the text border's width ([`BORDER_WIDTH_CODE_VERSION`]); below it the code
    /// does not exist and its characters show as text, backslash included
    /// ([`crate::text_codes::ExpandedText::with_border_width_as_text`]). `\E` borders in every era.
    pub border_width_code: bool,
    /// A bordered ASCII space is 2 screen pixels wider than its borders make it
    /// ([`BORDERED_SPACE_TWO_PX_VERSION`]); below it the extra is the presentation scale.
    pub bordered_space_two_px: bool,
    /// A `\r[` code whose base or ruby runs to the end of the message stops before a last
    /// character that is one byte in Shift-JIS ([`RUBY_WHOLE_MESSAGE_VERSION`]; every build
    /// before v2.20 does, [`CompatProfile::with_executable`]).
    pub ruby_drops_last_byte: bool,
    /// A bordered ASCII space adds no width past its borders (a build before editor 2.20): it
    /// takes precedence over [`Self::bordered_space_two_px`].
    pub bordered_space_zero: bool,
    /// A space's advance is rounded half up at the supersampled size (`+ N / 2`, not `+ N / 4`)
    /// in a game built before editor 2.20.
    pub space_advance_half_round: bool,
    /// `\ay[n]` resets the line's height so far ([`AY_RESETS_LINE_HEIGHT_VERSION`]); `\ax`, `\mx`
    /// and `\my` never do.
    pub ay_resets_line_height: bool,
    /// A line with no character, image or pen move takes no line spacing
    /// ([`EMPTY_LINE_SPACING_VERSION`]).
    pub empty_line_skips_spacing: bool,
    /// `\ay[n]` and `\my[n]` record the line's top and height before they move the pen rather
    /// than after, which sets how tall a text box is when a line ends in one
    /// ([`PEN_Y_RECORDS_BEFORE_MOVE_VERSION`], [`PEN_Y_RECORDS_BEFORE_MOVE_FIRST_BUILD`]).
    pub pen_y_records_before_move: bool,
    /// A named font found nowhere takes the UI face before the fixed-pitch Japanese one
    /// ([`UI_FONT_STAND_IN_VERSION`]); below it the fixed-pitch face comes first.
    pub unknown_font_takes_ui_face: bool,
    /// The highest command 124 picture field answered: 20 below 2.26, 22 below 3.00, 24 below
    /// 3.50, then 35. A field past it (and not past 35) reads -1.
    pub picture_info_max_field: i32,
    /// Command 124's "Moving?" field of the hero, a follower or an erased event stays 1 for a
    /// few ticks after the last movement ([`MOVING_GRACE_VERSION`]).
    pub moving_grace_window: bool,
    /// Command 124 reads the facing a map event has turned to as the main event started
    /// ([`START_FACING_READ_VERSION`]).
    pub scripts_read_start_facing: bool,
    /// A held direction runs the touch check on the position the hero's step runs into before
    /// every step, open or not ([`TOUCH_ON_REFUSED_STEP_VERSION`]).
    pub touch_checks_every_step: bool,
    /// How a stretched file picture's box is placed: from the data version
    /// ([`INTEGER_PICTURE_BOX_VERSION`]) unless the executable's version decides
    /// ([`Self::with_executable`]).
    pub picture_box: PictureBox,
    /// A file or window picture's texture is held premultiplied by its alpha
    /// ([`PMA_PICTURE_VERSION`], [`PMA_PICTURE_FIRST_BUILD`]): a `Multiply` picture's first pass
    /// and the part of its brightness above 255, which the second pass adds, apply the alpha a
    /// second time. A text picture and the other blends are unaffected.
    pub pma_picture_textures: bool,
    /// A nearest-pixel stretched picture reads, for each destination pixel, the texel under the
    /// pixel's centre ([`NEAREST_PIXEL_CENTRE_VERSION`]; a Ver 3 executable decides when known,
    /// [`Self::with_executable`]); Ver 2 runtimes read the texel at the pixel's corner.
    pub nearest_pixel_centre: bool,
    /// What a `\sp[n]` does with the typewriter's overshoot.
    pub inline_speed_overshoot: InlineSpeedOvershoot,
    /// The game's executable is a build before v2.20 (file version `1.0`: v2.02a, v2.10,
    /// [`ExeVersion::PRE_V220_GAME`]), which answers fewer system variables: the ones
    /// [`pre_v220_system_variable_reads_minus_one`] names read -1. The data of these builds reads
    /// as 2.29 and cannot tell them apart; only the executable can, so the gate is off when it is
    /// unknown ([`Self::with_executable`]).
    pub pre_v220_system_variables: bool,
    /// System variable 30 is an ordinary stored variable the clock never touches (data before
    /// [`CLOCK_MILLIS_VERSION`]: v2.0x to v2.23 executables read what was last written). From
    /// there on it is the milliseconds inside the current play second.
    pub stored_play_millis: bool,
    /// Events replace the game's fonts through system strings 62..=65 and 67
    /// (`9900062..`), from build [`FONT_SLOT_STRINGS_FIRST_BUILD`] on; earlier builds
    /// ignore the write.
    pub font_slot_strings: bool,
    /// A sub-font the game leaves unnamed takes the UI font of the data's language
    /// ([`EMPTY_SUB_FONT_DEFAULT_FIRST_BUILD`], [`Self::font_language`]; the executable decides, so off
    /// when it is unknown: [`Self::with_executable`]) instead of the primary
    /// font.
    pub empty_sub_font_default: bool,
    /// The language setting that picks the UI font table (`Game.dat` settings byte 17 modulo
    /// 100: 0 and 1 Japanese, 2 Korean, 3 Traditional Chinese, 4 Simplified Chinese, 5 to 7
    /// Western).
    pub font_language: u8,
    /// The game's executable is a build before v2.20, whose font builder calls the ANSI
    /// `CreateFontA` with the face name's Shift-JIS bytes ([`Self::with_executable`]; off when
    /// the executable is unknown).
    pub pre_v220_ansi_fonts: bool,
    /// The game's executable is a v3.x build, whose fonts are Unicode ones
    /// ([`Self::with_executable`]; off when the executable is unknown).
    pub v3_executable_fonts: bool,
    /// The host the engine stands for ([`Self::with_host_locale`]).
    pub host_locale: HostLocale,
}

/// The Windows the original runtime runs on, as far as it shows in what it draws: the system code
/// page decides how a pre-v2.20 `Game.exe`'s ANSI font calls read a Shift-JIS face name
/// ([`CompatProfile::ansi_face_falls_to_fixed_pitch`]).
///
/// [`Self::Japanese`] is the default and today's behaviour: the face name is read as Shift-JIS and
/// `MS Gothic` is found. [`Self::English`] is a Western code page (the host the reference frames
/// were captured on): the same bytes name no face and GDI draws `Courier New`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostLocale {
    /// A Japanese Windows (code page 932).
    #[default]
    Japanese,
    /// An English Windows (code page 1252).
    English,
}

impl HostLocale {
    /// The spelling the settings use: `ja` or `en`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Japanese => "ja",
            Self::English => "en",
        }
    }

    /// The locale `text` spells (`ja` or `en`, in any letter case, spaces trimmed).
    pub fn from_name(text: &str) -> Option<Self> {
        let text = text.trim();
        [Self::Japanese, Self::English]
            .into_iter()
            .find(|locale| locale.name().eq_ignore_ascii_case(text))
    }
}

/// The adjusted version (Ver 3.60) from which a script reads the facing a map event took as it
/// started, or got back as it ended, in the same tick
/// ([`CompatProfile::scripts_read_start_facing`]). Nothing older is known either way.
pub const START_FACING_READ_VERSION: i32 = 360;

/// The first data version whose system variable 30 is a clock reading. Executables up to v2.23
/// keep a plain stored value there; v3.35 and later read the clock. Nothing is known between, so
/// the clock reading starts at the first version after the last stored one.
pub const CLOCK_MILLIS_VERSION: i32 = 224;

/// The face an ANSI font call falls to when the host's code page cannot read the face name.
pub const ANSI_FACE_FALLBACK: &str = "Courier New";

/// Whether system variable `n` reads -1 in a `Game.exe` before v2.20: in v2.10 nothing above 112
/// reads, nor do 51, 69, 70, 75, 76 and 83. v2.02a also stops at 111 and lacks 50, which the
/// executable's version cannot tell from v2.10's.
pub const fn pre_v220_system_variable_reads_minus_one(n: u32) -> bool {
    n >= 113 || matches!(n, 51 | 69 | 70 | 75 | 76 | 83)
}

impl CompatProfile {
    /// The profile of data adjusted to `adjusted_version` with the `Game.dat` footer byte
    /// `footer_byte`: the single source of truth for every gate.
    ///
    /// `adjusted_version` is the word [`crate::SystemInfo::adjusted_version`] holds, "Latest"
    /// already normalized for the pre-2.20 footers.
    pub const fn from_adjusted_version(adjusted_version: i32, footer_byte: u8) -> Self {
        let legacy_choice_window =
            footer_byte == V2_GAME_DAT_FOOTER || adjusted_version < CHOICE_MARGIN_VERSION;
        let before_3739 = adjusted_version < EVENT_EDGE_FIX_VERSION;
        Self {
            event_edges_wrap_every_side: adjusted_version >= 300 && before_3739,
            info_effect_option: true,
            passability_footprint: adjusted_version >= 300,
            tiles_past_set_open: adjusted_version < 300,
            passability_feet_row: adjusted_version >= FEET_ROW_VERSION,
            direction_above_fields: true,
            real_results_snap: adjusted_version >= REAL_SNAP_VERSION,
            real_results_flip: adjusted_version >= REAL_SNAP_VERSION && before_3739,
            common_events_follow_map: adjusted_version >= SELF_VARS_FOLLOW_MAP_VERSION,
            erase_halts_move_route: adjusted_version >= ERASE_HALTS_ROUTE_VERSION,
            erase_resets_effects: adjusted_version >= ERASE_RESETS_EFFECTS_VERSION,
            picture_move_preserves_link: adjusted_version >= PRESERVE_MOVE_LINK_VERSION,
            picture_hover_excludes_far_edges: adjusted_version >= PICTURE_HOVER_EXCLUSIVE_VERSION,
            find_path_defaults_to_map_loop: adjusted_version >= FIND_PATH_LOOP_VERSION,
            shift_v2_tile_passability_slots: adjusted_version < SLOT_SHIFT_VERSION,
            choice_margins_enabled: !legacy_choice_window,
            choice_reads_key_input: adjusted_version >= CHOICE_KEY_INPUT_VERSION,
            basic_keys_follow_key_input: legacy_choice_window,
            message_showing_is_sampled: legacy_choice_window,
            missing_name_reads_minus_one: adjusted_version >= MISSING_NAME_READ_VERSION,
            erased_picture_reads_minus_one: adjusted_version
                >= ERASED_PICTURE_READS_MINUS_ONE_VERSION,
            variable_bit_operators_and_sqrt: adjusted_version >= VER_350_OPERATORS_VERSION,
            string_condition_extended_operators: adjusted_version >= VER_350_OPERATORS_VERSION,
            real_angle_adds_full_turn: adjusted_version >= REAL_ANGLE_FULL_TURN_VERSION,
            screen_size_sysvars_enabled: adjusted_version >= SCREEN_SIZE_SYSVARS_VERSION,
            string_cut_regex_and_temp_db_enabled: adjusted_version >= VER_350_OPERATORS_VERSION,
            picture_show_preserves_motion: adjusted_version >= VER_350_OPERATORS_VERSION,
            picture_at_pixel_reads: adjusted_version >= VER_350_OPERATORS_VERSION,
            regex_extract_one_enabled: adjusted_version >= REGEX_EXTRACT_ONE_VERSION,
            negative_picture_screen_tone: adjusted_version >= NEGATIVE_PICTURE_SCREEN_TONE_VERSION,
            picture_pattern_last_cell: adjusted_version >= PICTURE_PATTERN_LAST_CELL_VERSION,
            extended_autotile_slots: adjusted_version >= EXTENDED_AUTOTILE_SLOTS_VERSION,
            border_width_code: adjusted_version >= BORDER_WIDTH_CODE_VERSION,
            bordered_space_two_px: adjusted_version >= BORDERED_SPACE_TWO_PX_VERSION,
            ruby_drops_last_byte: adjusted_version < RUBY_WHOLE_MESSAGE_VERSION,
            bordered_space_zero: false,
            space_advance_half_round: false,
            ay_resets_line_height: adjusted_version >= AY_RESETS_LINE_HEIGHT_VERSION,
            empty_line_skips_spacing: adjusted_version < EMPTY_LINE_SPACING_VERSION,
            pen_y_records_before_move: adjusted_version >= PEN_Y_RECORDS_BEFORE_MOVE_VERSION,
            unknown_font_takes_ui_face: adjusted_version >= UI_FONT_STAND_IN_VERSION,
            moving_grace_window: adjusted_version >= MOVING_GRACE_VERSION,
            scripts_read_start_facing: adjusted_version >= START_FACING_READ_VERSION,
            touch_checks_every_step: adjusted_version < TOUCH_ON_REFUSED_STEP_VERSION,
            picture_box: if adjusted_version < INTEGER_PICTURE_BOX_VERSION {
                PictureBox::FloatFloor
            } else {
                PictureBox::IntegerOffsets
            },
            pma_picture_textures: adjusted_version >= PMA_PICTURE_VERSION,
            nearest_pixel_centre: adjusted_version >= NEAREST_PIXEL_CENTRE_VERSION,
            picture_info_max_field: picture_info_max_field(adjusted_version),
            inline_speed_overshoot: if adjusted_version < SPEED_DELTA_CLAMP_VERSION {
                InlineSpeedOvershoot::None
            } else if adjusted_version < SPEED_SAVED_POSITION_VERSION {
                InlineSpeedOvershoot::DeltaClamp
            } else {
                InlineSpeedOvershoot::SavedPosMap
            },
            pre_v220_system_variables: false,
            stored_play_millis: adjusted_version < CLOCK_MILLIS_VERSION,
            font_slot_strings: false,
            empty_sub_font_default: false,
            font_language: DEFAULT_FONT_LANGUAGE,
            pre_v220_ansi_fonts: false,
            v3_executable_fonts: false,
            host_locale: HostLocale::Japanese,
        }
    }

    /// The profile for a host of `locale` ([`Self::host_locale`]).
    #[must_use]
    pub const fn with_host_locale(mut self, locale: HostLocale) -> Self {
        self.host_locale = locale;
        self
    }

    /// A named font no installed face answers draws [`ANSI_FACE_FALLBACK`]: a v3.x game on a
    /// [`HostLocale::English`] host, whose mapper picks a fixed-pitch face for a request in the
    /// default character set. A Japanese host asks in Shift-JIS and gets `MS Gothic`.
    pub const fn missing_named_face_falls_to_fixed_pitch(&self) -> bool {
        self.v3_executable_fonts && matches!(self.host_locale, HostLocale::English)
    }

    /// A named font whose face name has a non-ASCII character draws [`ANSI_FACE_FALLBACK`]: the
    /// game is a pre-v2.20 build and the host is [`HostLocale::English`], whose code page reads
    /// the Shift-JIS bytes of the name as no face. The text itself keeps decoding as Shift-JIS.
    pub const fn ansi_face_falls_to_fixed_pitch(&self) -> bool {
        self.pre_v220_ansi_fonts && matches!(self.host_locale, HostLocale::English)
    }

    /// Text drawn through the [`ANSI_FACE_FALLBACK`] reads each byte of its Shift-JIS encoding as
    /// a character of the host's code page: a pre-v2.20 build on a [`HostLocale::English`] host
    /// (code page 1252) draws a full-width character as two Latin characters. A Japanese host
    /// reads the same bytes as Shift-JIS, so nothing changes there.
    pub const fn ansi_text_reads_as_code_page(&self) -> bool {
        self.pre_v220_ansi_fonts && matches!(self.host_locale, HostLocale::English)
    }

    /// The profile with the language the data's settings name ([`Self::font_language`]).
    #[must_use]
    pub const fn with_font_language(mut self, language: u8) -> Self {
        self.font_language = language;
        self
    }

    /// The profile with the gates the game's executable decides: `version` is its file version,
    /// `None` when unknown (which changes nothing).
    #[must_use]
    pub const fn with_executable(mut self, version: Option<ExeVersion>) -> Self {
        if let Some(version) = version {
            self.pre_v220_system_variables = version.is_pre_v220_game();
            self.pre_v220_ansi_fonts = version.is_pre_v220_game();
            self.v3_executable_fonts = version.major == 3;
            if version.major == 3 {
                self.event_edges_wrap_every_side = version.minor < EVENT_EDGE_FIX_BUILD;
                self.passability_footprint = true;
                self.tiles_past_set_open = false;
                self.passability_feet_row &= version.minor >= FEET_ROW_FIRST_BUILD;
                self.direction_above_fields = version.minor >= DIRECTION_ABOVE_FIRST_BUILD;
                self.info_effect_option = version.minor >= EVENT_EDGE_FIX_BUILD;
                self.real_results_snap &= version.minor >= REAL_SNAP_FIRST_BUILD;
                self.real_results_flip =
                    self.real_results_snap && version.minor < REAL_FLIP_FIX_BUILD;
            } else if version.major == 2 || version.is_pre_v220_game() {
                self.event_edges_wrap_every_side = false;
                self.passability_footprint = false;
                self.tiles_past_set_open = true;
                self.passability_feet_row = false;
                self.direction_above_fields = false;
                self.info_effect_option = false;
                self.real_results_flip = false;
            }
            // Other versions name no runtime (the engine's own executable, for one).
            if version.major == 3 {
                self.common_events_follow_map = version.minor >= SELF_VARS_FOLLOW_MAP_FIRST_BUILD;
            } else if version.major == 2 || version.is_pre_v220_game() {
                self.common_events_follow_map = false;
            }
            self.bordered_space_zero = version.is_pre_v220_game();
            if version.is_pre_v220_game() {
                self.bordered_space_two_px = false;
            } else if version.major == 2 {
                self.bordered_space_two_px = true;
            }
            self.space_advance_half_round = version.is_pre_v220_game();
            // The minor part is the version's digits as written: v2.24 is 24, v2.264 is 264.
            self.ruby_drops_last_byte =
                version.is_pre_v220_game() || (version.major == 2 && version.minor < 100);
            self.empty_sub_font_default = version.major > 3
                || (version.major == 3 && version.minor >= EMPTY_SUB_FONT_DEFAULT_FIRST_BUILD);
            self.font_slot_strings = version.major > 3
                || (version.major == 3 && version.minor >= FONT_SLOT_STRINGS_FIRST_BUILD);
            if version.is_pre_v220_game() || version.major < 3 {
                self.inline_speed_overshoot = InlineSpeedOvershoot::None;
            } else if version.major == 3 {
                self.inline_speed_overshoot = if version.minor < SPEED_DELTA_CLAMP_FIRST_BUILD {
                    InlineSpeedOvershoot::None
                } else if version.minor < SPEED_SAVED_POSITION_FIRST_BUILD {
                    InlineSpeedOvershoot::DeltaClamp
                } else {
                    InlineSpeedOvershoot::SavedPosMap
                };
            }
            self.nearest_pixel_centre = version.major >= 3;
            if version.is_pre_v220_game()
                || version.major == 2
                || (version.major == 3 && version.minor < PEN_Y_RECORDS_BEFORE_MOVE_FIRST_BUILD)
            {
                self.pen_y_records_before_move = false;
            }
            if version.major > 3 || (version.major == 3 && version.minor >= PMA_PICTURE_FIRST_BUILD)
            {
                self.pma_picture_textures = true;
            } else if version.major <= 3 {
                self.pma_picture_textures = false;
            }
            if version.is_pre_v220_game() {
                self.picture_box = PictureBox::FloatFloor;
            } else if version.major == 3 {
                self.picture_box = if version.minor < INTEGER_OFFSETS_FIRST_BUILD {
                    PictureBox::FrameTruncate
                } else if version.minor < FLOAT_TRUNCATE_FIRST_BUILD {
                    PictureBox::IntegerOffsets
                } else {
                    PictureBox::FloatTruncate
                };
            }
        }
        self
    }

    /// "Latest" data (adjusted version [`LATEST_ADJUSTED_VERSION`], the v2.20+ footer): every gate
    /// open, no legacy workaround.
    pub const fn latest() -> Self {
        Self::from_adjusted_version(LATEST_ADJUSTED_VERSION, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 2.00 game: the 2.0x footer, adjusted version 200.
    pub const fn v200() -> Self {
        Self::from_adjusted_version(200, V2_GAME_DAT_FOOTER)
    }

    /// A Ver 2.24 game: adjusted version 224.
    pub const fn v224() -> Self {
        Self::from_adjusted_version(224, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 3.00 game: adjusted version 300.
    pub const fn v300() -> Self {
        Self::from_adjusted_version(300, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 3.30 game: adjusted version 330.
    pub const fn v330() -> Self {
        Self::from_adjusted_version(330, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 3.69 game: adjusted version 369.
    pub const fn v369() -> Self {
        Self::from_adjusted_version(369, V230_GAME_DAT_FOOTER)
    }

    /// True if the data is below version 2.30 or has the 2.0x footer: the legacy choice window
    /// ([`crate::SystemInfo::legacy_choice_window`]).
    pub const fn legacy_choice_window(&self) -> bool {
        !self.choice_margins_enabled
    }
}

impl Default for CompatProfile {
    /// [`Self::latest`].
    fn default() -> Self {
        Self::latest()
    }
}

#[cfg(test)]
mod tests;
