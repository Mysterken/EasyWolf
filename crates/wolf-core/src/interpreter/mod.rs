//! Event command interpreter: messages (101), choices (102), conditions
//! (111) and string conditions (112), variable, string and database
//! operations (121, 122, 250), common event calls (210, 300), loops (170,
//! 179, 171, 176, 498), waits (180), aborts (172), sound requests (140), map
//! transfers (130), key input (123), pictures (150), picture effects (290),
//! information reads (124: the leader's position, the playing BGM, picture
//! state), background music (140), the screen color tone (151), the
//! party's sprites (270), transition settings (160) and transitions (161,
//! 162), erasing events (173), move routes (201), waits for every move
//! route (202), saving and loading (220) and reading and writing saved
//! variables (221, 222).
//!
//! Branches are flat command runs, nested by `branch_depth`. A condition or
//! choice at depth `d` is followed, at depth `d`, by its case markers (`401`
//! with a case number, `420` else, `421` cancel) and a `499` end; each case's
//! body sits at depth `d + 1`. Taking a case jumps past its marker; reaching
//! the next marker at the end of a body jumps past the `499`. Loops work the
//! same way: the body at `d + 1`, a `498` end at `d`.
//!
//! A running event is a stack of frames: the map event's page (or the
//! common event started by its trigger), then one per common event called.
//! A common event's frames use its common self variables in
//! [`EventWorld::common_selves`], which outlive the call.
//!
//! Not implemented, and skipped: the command forms not decoded below (a
//! string condition skipped runs no case), and every other opcode. Each
//! skipped command is reported once per place it occurs
//! ([`EventInterpreter::take_unsupported`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use wolf_parsers::{EventCommand, WolfEncoding};

use crate::actor::{MoveRoute, ROUTE_WAIT, RouteTarget};
use crate::audio::{
    AudioRequest, BGM_LIST_TYPE, BGS_LIST_TYPE, BgmChange, BgmTrack, MAP_BGS_FADE, MapBgs,
    SE_LIST_TYPE, SoundEffect, bgm_pitch_percent, bgm_volume_percent, list_entry, map_bgs,
    map_music, pan_factor, parse_audio_spec,
};
use crate::character_effect::{
    CharacterChange, CharacterChangeRequest, CharacterEffect, CharacterEffectRequest,
};
use crate::choice_hit::{ChoiceHitLayout, ChoiceHitSettings};
use crate::command_list::CommandList;
use crate::common_event::{CommonEventDef, CommonEvents, MAX_NUMBER_ARGS, MAX_STRING_ARGS};
use crate::compat::CompatProfile;
use crate::contact::HalfPoint;
use crate::database::{Databases, DbAddress, DbCell, DbKind, DynamicEdit, NameRead};
use crate::direction::Direction;
use crate::input::{
    DirectionCodes, DirectionState, HeldFrames, InputSnapshot, MouseState, WaitCodes,
};
use crate::key_input::{self, BasicKeyRead, BasicKeyReads, KeyInput};
use crate::key_permissions::{KeyMask, KeyPermissions};
use crate::map_edit::{ChipOverwrite, literal_chip_slot, slot_tile};
use crate::map_info::{CharacterLookup, FollowerPlace, MapInfo};
use crate::message::{ShownMessage, Typewriter, display_lines_with, face_id, message_body};
use crate::parallel::NO_MAP_EVENT;
use crate::party::Party;
use crate::picture::{
    Anchor, BlendMode, Metrics, PictureAction, PictureChange, PictureCommand, PictureMetrics,
    PictureSource, Pictures, SAME,
};
use crate::picture_effect::{PatternMode, PictureEffect};
use crate::random::{RandomSource, SeededRandom, SharedRandom};
use crate::save::{
    BgmLevels, DEFAULT_SAVE_PATH, MapTiles, NativeBase, SYSTEM_CURRENT_SAVE,
    SYSTEM_SAVE_READ_CHECK, SaveData, SavedBgs, SavedEvent, Saves,
};
use crate::screen::{MapZoom, ScreenScroll, ScreenShake, ScreenTone};
use crate::screen_position::{ScreenSpace, SubMode};
use crate::string_command::{
    SpecialSources, StringServices, TextInput, TextInputAnswer, TextInputRequest, decode_file,
    encode_file, may_save_to, run_special_command_xy,
};
use crate::system_info::{
    SYSTEM_ALLOW_MOUSE_ON_WINDOWS, SYSTEM_CHOICE_CANCEL_SE, SYSTEM_CHOICE_CONFIRM_SE,
    SYSTEM_CHOICE_CURSOR_SE, SYSTEM_FACE_GRAPHIC_INDEX, SYSTEM_INITIAL_CHOICE,
    SYSTEM_MESSAGE_SHOWING, SYSTEM_MESSAGE_SPEED, SYSTEM_MESSAGE_WAIT, SYSTEM_MOUSE_X,
    SYSTEM_MOUSE_Y, SYSTEM_PICTURE_TEXT_SPEED, SYSTEM_RUBY_FONT_SIZE, SYSTEM_SCREEN_HEIGHT,
    SYSTEM_SCREEN_WIDTH, SYSTEM_STRING_CHOICE_COUNT, SYSTEM_STRING_FIRST_CHOICE, SYSTEM_TILE_SIZE,
    is_read_only_system,
};
use crate::text_codes::{
    Align, ExpandedText, FormatCode, InlineImage, TextSpan, encode_markers, expand,
    expand_regex_values, expand_values,
};
use crate::tile_passability::TilePassability;
use crate::trace::{CommandTrace, TraceHandle, TraceIndex, TraceSpace, TraceValue, VarWriteTrace};
use crate::transition::{ScreenTransition, TRANSITION_IMAGE_TYPE, Transition};
use crate::variables::{
    COMMON_SELF_STRINGS, CommonSelves, Comparison, DbRef, EventScope, SYSTEM_BGM_PITCH,
    SYSTEM_BGM_VOLUME, SYSTEM_HERO_MOVING, SYSTEM_STRING_MESSAGE_PREFIX,
    SYSTEM_STRING_MESSAGE_SUFFIX, SYSTEM_STRING_MESSAGE_TEXT, VarRef, VariableStore,
};
use crate::xy_array::XyTarget;
use wolf_parsers::map::page_options;

/// Command 101: show a message, then wait for confirm.
pub const OPCODE_MESSAGE: u32 = 101;
/// Command 102: show choices and branch on the one picked.
pub const OPCODE_CHOICES: u32 = 102;
/// Command 111: branch on variable conditions.
pub const OPCODE_CONDITION: u32 = 111;
/// Command 112: branch on string conditions.
pub const OPCODE_STRING_CONDITION: u32 = 112;
/// Command 103: a comment.
pub const OPCODE_COMMENT: u32 = 103;
/// Command 106: debug text, shown only in the editor's debug window.
pub const OPCODE_DEBUG_TEXT: u32 = 106;
/// Command 107: clear the editor's debug window.
pub const OPCODE_CLEAR_DEBUG_TEXT: u32 = 107;
/// Command 121: integer variable operation.
pub const OPCODE_VARIABLE: u32 = 121;
/// Command 122: string variable operation.
pub const OPCODE_STRING: u32 = 122;
/// Command 122 flags, bits 8..12 and 18: the operation (editor list
/// "=; +=; Copy First Line Of...; Cut First Line Of...; Cut First Character
/// Of...; Load File; ...; Remove All...; Replace; Cut Up To...; Cut
/// After...").
const STRING_OPERATION: i32 = 0x40F00;
const STRING_ASSIGN: i32 = 0;
/// Append to the destination (`+=`).
const STRING_APPEND: i32 = 0x100;
const STRING_COPY_FIRST_LINE: i32 = 0x200;
const STRING_CUT_FIRST_LINE: i32 = 0x300;
const STRING_CUT_FIRST_CHARACTER: i32 = 0x400;
/// Cut Last Character (`0x40100`, "末尾1文字切り出し"): the source's last
/// character; the cut leaves the rest.
const STRING_CUT_LAST_CHARACTER: i32 = 0x40100;
/// Remove every occurrence of the source from the destination.
const STRING_REMOVE_ALL: i32 = 0x800;
const STRING_REPLACE: i32 = 0x900;
const STRING_CUT_UP_TO: i32 = 0xA00;
const STRING_CUT_AFTER: i32 = 0xB00;
/// Load File: the source names the file.
const STRING_LOAD_FILE: i32 = 0x500;
/// Save to File: the destination's text goes to the file the source names.
const STRING_SAVE_FILE: i32 = 0x600;
/// Get File List of Folder: the names in the folder the source names,
/// joined by `\n`.
const STRING_LIST_FOLDER: i32 = 0x700;
/// Load File (Decrypt): the file's text, read without the destination.
const STRING_LOAD_DECRYPT: i32 = 0xe00;
/// Remove Special Characters (`0x40000`): the source without its formatting, color, icon and
/// alignment codes and ruby readings ([`crate::text_codes::strip_markers`]); it does not read the
/// destination.
const STRING_STRIP_MARKERS: i32 = 0x4_0000;
/// Cut Source Up To (`0x40300`): the part of the source before the first occurrence of
/// `str_args[1]` goes to the destination and the part after it stays in the source variable
/// (`<<NotFound>>` and the source untouched without one); it does not read the destination.
const STRING_CUT_SOURCE_UP_TO: i32 = 0x4_0300;
/// Regex Replace and the two Regex Extract forms (all matches, one match).
/// Game.exe charges them like a file operation; all three are modelled
/// ([`crate::ecma_regex`]).
const STRING_REGEX_REPLACE: i32 = 0x40400;
const STRING_REGEX_EXTRACT_ALL: i32 = 0x40500;
const STRING_REGEX_EXTRACT_ONE: i32 = 0x40600;
/// What a folder listing answers for an empty or unlistable path.
const STRING_FOLDER_ERROR: &str = "<<ERROR>>";
/// What a decrypting load answers for a file it cannot open.
const STRING_NO_FILE: &str = "<NoFile>";
/// The special command `<<NAME>>` of the source.
const STRING_SPECIAL: i32 = 0x40200;
/// Command 122 source 3: keyboard input.
const STRING_SOURCE_KEYBOARD: i32 = 3;
/// Command 122 flag: keyboard input ends on the cancel key.
const STRING_INPUT_CANCELLABLE: i32 = 0x1000;
/// Command 122 flag: keyboard input starts with the destination's text.
const STRING_INPUT_INITIAL_TEXT: i32 = 0x2000;
/// Command 122 flags: the destination is the variable the given one holds.
const STRING_INDIRECT_DEST: i32 = 0x10;
/// What "Cut Up To" / "Cut After" leave when the source is not found.
const STRING_NOT_FOUND: &str = "<<NotFound>>";
/// Command 123: key input.
pub const OPCODE_KEY_INPUT: u32 = 123;
/// Command 124: other values into a variable (see
/// `apply_info_operation`).
pub const OPCODE_VARIABLE_PLUS: u32 = 124;
/// Command 151: change the screen's color tone.
pub const OPCODE_SCREEN_TONE: u32 = 151;
/// Command 270: party sprites.
pub const OPCODE_PARTY: u32 = 270;
/// Command 160: set how later screen transitions are drawn.
pub const OPCODE_TRANSITION: u32 = 160;
/// Command 161, "Prepare Transition (Stop Screen)": freeze the screen.
pub const OPCODE_PREPARE_TRANSITION: u32 = 161;
/// Command 162, "Execute Transition": fade from the frozen screen to the
/// scene.
pub const OPCODE_EXECUTE_TRANSITION: u32 = 162;
/// Command 201: give a character a move route.
pub const OPCODE_MOVE_ROUTE: u32 = 201;
/// Command 202: wait until no character runs a move route of command 201.
pub const OPCODE_WAIT_ROUTES: u32 = 202;
/// Command 220: save or load the game (see
/// [`EventInterpreter::resume`]).
pub const OPCODE_SAVE_LOAD: u32 = 220;
/// Command 221: read a variable from a save file without loading it.
pub const OPCODE_READ_SAVE: u32 = 221;
/// Command 222: write a variable into a save file.
pub const OPCODE_WRITE_SAVE: u32 = 222;
/// Command 220 modes (`int_args[0]`, read as written): "Save; Load;
/// Replay".
const SAVE_MODE_SAVE: i32 = 0;
const SAVE_MODE_LOAD: i32 = 1;
/// Command 222 adds this to the frame's command count.
const WRITE_SAVE_COMMAND_COST: u64 = 10;
/// Command 221 adds this to the frame's command count, as command 222 does.
const READ_SAVE_COMMAND_COST: u64 = 10;
/// Command 122's file and regex operations add this to the frame's command
/// count (Game.exe adds 0x32 on each).
const HEAVY_IO_COMMAND_COST: u64 = 50;
/// Command 211: mark a map event to start, or reserve a common event to run
/// as the next main event.
pub const OPCODE_RESERVE_EVENT: u32 = 211;
/// Command 230, "Non-Running Events Movement ON": map events go on moving by
/// their move type while a main event runs (Game.exe sets a flag).
pub const OPCODE_EVENTS_MOVE_ON: u32 = 230;
/// Command 231, "Non-Running Events Movement OFF" (Game.exe clears it).
pub const OPCODE_EVENTS_MOVE_OFF: u32 = 231;
/// Command 210 / 211 targets below this are map event IDs.
const COMMON_EVENT_BASE: i32 = 500_000;
/// Command 210 / 211 targets from this on are relative to the running
/// common event: `600100` is itself.
const RELATIVE_COMMON_EVENT_BASE: i32 = 600_000;
const RELATIVE_COMMON_EVENT_SELF: i32 = 600_100;
/// Command 160 `int_args[1]`: the frames (bits 0..16, unless a third
/// argument gives them) and "(Wait)" (bit 16).
const TRANSITION_FRAMES: i32 = 0xFFFF;
const TRANSITION_WAIT: i32 = 0x1_0000;
/// Command 221 `int_args[3]` bit: the variable to read is the value of
/// `int_args[2]`.
const READ_SAVE_INDIRECT: i32 = 0x01;
/// Command 130: transfer a character to a map position.
pub const OPCODE_TRANSFER: u32 = 130;
/// Command 140: music, background sounds and sound effects (see
/// `sound_command`).
pub const OPCODE_SOUND: u32 = 140;
/// Command 150: show, move or erase pictures (see `picture_command`).
pub const OPCODE_PICTURE: u32 = 150;
/// Command 290: picture, character, map or mask effects (picture effects,
/// see `effect_command`, character flash and shake, see
/// `character_effect_command`, and the map's zoom, see
/// `map_zoom_command`).
pub const OPCODE_EFFECT: u32 = 290;
/// Command 126: enable or disable basic keys (see
/// [`KeyPermissions::apply`]).
pub const OPCODE_KEY_PERMISSIONS: u32 = 126;
/// Command 125: allow or forbid moving the hero by clicking (Game.exe
/// handler; see [`EventWorld::click_move`]).
pub const OPCODE_CLICK_MOVE: u32 = 125;

/// The key code command 125's simulated key press takes for Enter
/// (`DIK_RETURN` 28 plus 100).
const KEY_CODE_ENTER: i32 = 128;
/// Command 241: change the tileset of the map shown to the one `int_args[0]`
/// names (Game.exe, handler).
pub const OPCODE_CHANGE_TILESET: u32 = 241;
/// Command 280: shake the screen (see `screen_shake_command`).
pub const OPCODE_SCREEN_SHAKE: u32 = 280;
/// Command 99: an editor checkpoint ("`Special` Checkpoint"). Game.exe's
/// dispatcher has no case for it and moves on.
pub const OPCODE_CHECKPOINT: u32 = 99;
/// Command 170: loop until broken.
pub const OPCODE_LOOP: u32 = 170;
/// Command 171: break the innermost loop.
pub const OPCODE_LOOP_BREAK: u32 = 171;
/// Command 176: go to the loop start ("Go to Loop Start"): ends this pass
/// of the innermost loop as its `498` would.
pub const OPCODE_LOOP_CONTINUE: u32 = 176;
/// Command 172: abort the running event (a common event returns to its caller).
pub const OPCODE_ABORT: u32 = 172;
/// Game End: quits the game.
pub const OPCODE_END_GAME: u32 = 175;
/// Command 173: erase a map event, at once or fading out (Game.exe
/// see `erase_command`).
pub const OPCODE_ERASE_EVENT: u32 = 173;
/// Command 179: loop `int_args[0]` times.
pub const OPCODE_LOOP_COUNT: u32 = 179;
/// Command 180: wait `int_args[0]` ticks.
pub const OPCODE_WAIT: u32 = 180;
/// Command 212: a label, the target of 213.
pub const OPCODE_LABEL: u32 = 212;
/// Command 213: jump to the label named `str_args[0]`.
pub const OPCODE_JUMP_TO_LABEL: u32 = 213;
/// Command 210: call a common event by ID (`500000 + id`).
pub const OPCODE_CALL: u32 = 210;
/// Command 250: database operation.
pub const OPCODE_DATABASE: u32 = 250;
/// Command 300: call a common event by the name in `str_args[0]`.
pub const OPCODE_CALL_BY_NAME: u32 = 300;
/// Command 105: close the message window.
pub const OPCODE_FORCE_CLOSE_MESSAGE: u32 = 105;
/// Command 174: back to the title screen.
pub const OPCODE_RETURN_TO_TITLE: u32 = 174;
/// Command 177: stop the updates of everything but pictures.
pub const OPCODE_STOP_NON_PIC: u32 = 177;
/// Command 178: resume them.
pub const OPCODE_RESUME_NON_PIC: u32 = 178;
/// Command 240: change the passability flags of a tile slot of the map's
/// tileset, or restore them all ([`crate::tile_passability::TilePassability`]).
pub const OPCODE_CHANGE_TILE_PASSABILITY: u32 = 240;
/// Command 242: overwrite a rectangle of map tiles.
pub const OPCODE_OVERWRITE_MAP_CHIPS: u32 = 242;
/// Command 281: scroll the screen, lock it or return it to the hero.
pub const OPCODE_SCROLL_SCREEN: u32 = 281;
/// A case of a condition (case `n` for its `n`-th condition) or a choice
/// (case `i + 2` for choice `i`).
pub const OPCODE_CASE: u32 = 401;
/// The else case of a condition.
pub const OPCODE_ELSE: u32 = 420;
/// The cancel case of a choice.
pub const OPCODE_CANCEL: u32 = 421;
/// The end of a loop (the "loop end" marker of a loop command's body).
pub const OPCODE_LOOP_END: u32 = 498;
/// Command 4: a comment of older tools, its text in `str_args[0]`.
pub const OPCODE_LEGACY_COMMENT: u32 = 4;
/// Command 104: close the open choice prompt and message at once.
pub const OPCODE_FORCE_CLOSE_CHOICE: u32 = 104;
/// Command 251: load a CSV file into a database type.
pub const OPCODE_DB_FILE_IO: u32 = 251;
/// Command 252: insert or delete rows of a database type.
pub const OPCODE_DB_DYNAMIC_ROW: u32 = 252;
/// Command 255: read a database cell into a variable or write one, laid out
/// as command 250 (`[type, data, field, flags, value]`).
pub const OPCODE_DB_QUERY: u32 = 255;
/// Command 257: insert, delete, copy or sort the rows or cells of a made-up
/// (`TempDB`) type.
pub const OPCODE_DB_TEMP_EDIT: u32 = 257;
/// Command 260: a network operation (offline here).
pub const OPCODE_NETWORK: u32 = 260;
/// A choice option or cancel delimiter, which ends the body that ran like
/// case 401.
pub const OPCODE_CASE_402: u32 = 402;
/// Command 1001: the Pro Editor's runtime initialisation.
pub const OPCODE_PRO_INIT: u32 = 1001;
/// Command 1000: the Pro Editor's save thumbnail snapshot (a no-op here).
pub const OPCODE_PRO_SAVE_THUMBNAIL: u32 = 1000;
/// Command 1002: the Pro Editor's event skip marker (a no-op here).
pub const OPCODE_PRO_SKIP_MARKER: u32 = 1002;
/// An empty line (every command list ends with one).
pub const OPCODE_BLANK: u32 = 0;
/// The end of a branch (the closing marker of a condition or choice body).
pub const OPCODE_BRANCH_END: u32 = 499;
/// Transfer target meaning the hero (the player).
pub const TRANSFER_TARGET_HERO: i32 = -1;
/// Transfer target reading the place from `SysDataBase` type 7.
pub(crate) const TRANSFER_TARGET_POSITION_LIST: i32 = -10001;
/// Transfer target `-2`: the running map event.
const TRANSFER_TARGET_THIS_EVENT: i32 = -2;
/// A resolved target of `-2` moves the hero on the current map.
const TRANSFER_RESOLVED_HERO: i32 = -2;
/// Resolved targets at or below this name no one.
const TRANSFER_NO_TARGET: i32 = -1000;
/// Map ID `-1`: the current map.
const TRANSFER_CURRENT_MAP: i32 = -1;
/// `SysDataBase` type 7, the position list (fields 0..=2: map ID, x, y).
const POSITION_LIST_TYPE: i32 = 7;
/// Flags bit 0: the coordinates are in half tiles.
const TRANSFER_HALF_TILES: i32 = 0x01;

/// Frames a running event may stack; deeper calls are skipped.
pub const MAX_CALL_DEPTH: usize = 64;
/// Commands one [`EventInterpreter::resume`] runs before yielding to the
/// host, so a loop without waits cannot freeze a frame.
pub const MAX_COMMANDS_PER_RESUME: usize = 100_000;

/// Case number of the first choice; choice `i` is case `i + 2`.
const FIRST_CHOICE_CASE: i32 = 2;

mod opcodes_audio;
mod opcodes_control;
mod opcodes_database;
mod opcodes_display;
mod opcodes_picture;
mod opcodes_variable;
mod opcodes_world;
mod scope;
#[cfg(test)]
mod tests;

pub(crate) use opcodes_audio::SOUND_PLAY;
use opcodes_audio::*;
use opcodes_control::*;
use opcodes_database::*;
use opcodes_display::*;
use opcodes_picture::*;
pub(crate) use opcodes_variable::parse_leading_int;
use opcodes_variable::*;
use opcodes_world::*;
use scope::*;

/// Condition header bit adding an else case.
const CONDITION_ELSE_FLAG: i32 = 0x10;

/// Call header bit: the last argument is the return value's destination.
const CALL_RETURN_FLAG: i32 = 0x0100_0000;

/// The buttons of one tick: those held, those pressed (held now, not on
/// the tick before), and those held on the tick before (for command 123's
/// released reads), with how long each has been held (for its read 4) and
/// the direction codes of this tick and the one before.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ControlInput {
    /// The buttons held on this tick.
    pub held: InputSnapshot,
    /// The buttons pressed on this tick (held now, not on the tick before).
    pub pressed: InputSnapshot,
    /// The buttons held on the tick before.
    pub previous: InputSnapshot,
    /// How many frames each button has been held.
    pub held_frames: HeldFrames,
    /// The direction codes of the keys held ([`DirectionState`]).
    pub directions: DirectionCodes,
    /// The tick before's.
    pub previous_directions: DirectionCodes,
    /// What command 123's waits read ([`WaitCodes`]).
    pub wait: WaitCodes,
}

impl ControlInput {
    /// Nothing held.
    pub const NONE: Self = Self::press(InputSnapshot::NONE);
    /// Confirm pressed.
    pub const CONFIRM: Self = Self::press(InputSnapshot {
        action: true,
        ..InputSnapshot::NONE
    });

    /// `keys`, all pressed this tick (no frames counted).
    pub const fn press(keys: InputSnapshot) -> Self {
        let directions = DirectionCodes::from_rest(&keys);
        let previous_directions = DirectionCodes::from_rest(&InputSnapshot::NONE);
        Self {
            held: keys,
            pressed: keys,
            previous: InputSnapshot::NONE,
            held_frames: HeldFrames::NONE,
            directions,
            previous_directions,
            wait: WaitCodes::pressed(
                &keys,
                &InputSnapshot::NONE,
                &directions,
                &previous_directions,
            ),
        }
    }

    /// The tick holding `now` after a tick holding `before`, itself after
    /// none (no frames counted, so no repeat).
    pub fn between(now: &InputSnapshot, before: &InputSnapshot) -> Self {
        let first = DirectionState::NONE.next(before, &InputSnapshot::NONE);
        let directions = first.next(now, before).codes();
        let previous_directions = first.codes();
        Self {
            held: *now,
            pressed: now.pressed_since(before),
            previous: *before,
            held_frames: HeldFrames::NONE,
            directions,
            previous_directions,
            wait: WaitCodes::pressed(now, before, &directions, &previous_directions),
        }
    }

    /// This tick with its presses taken: none pressed, nothing for a wait
    /// to read, and no mouse press or release edge (the mouse is as held in
    /// the previous tick too).
    pub const fn without_presses(&self) -> Self {
        Self {
            pressed: InputSnapshot::NONE,
            wait: WaitCodes::NONE,
            previous: InputSnapshot {
                mouse: self.held.mouse,
                ..self.previous
            },
            ..*self
        }
    }

    /// This tick without a mouse press or release edge (the mouse is as held
    /// in the previous tick too); `pressed` and `wait` stay intact.
    pub const fn without_mouse_presses(&self) -> Self {
        Self {
            previous: InputSnapshot {
                mouse: self.held.mouse,
                ..self.previous
            },
            ..*self
        }
    }

    fn confirm(&self) -> bool {
        self.pressed.action
    }
}

/// Everything events read and write besides the map: variables, databases,
/// the common events they call, pictures, and the random numbers they roll.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventWorld {
    /// The normal, string, system and self variables.
    pub variables: VariableStore,
    /// The user, variable and system databases.
    pub databases: Databases,
    /// The common events that commands can call.
    pub common_events: CommonEvents,
    /// Every common event's self variables.
    pub common_selves: CommonSelves,
    /// The pictures shown.
    pub pictures: Pictures,
    /// The map and its characters as command 124 reads them, taken by the
    /// [`crate::EventRunner`] before the events run.
    pub map_info: MapInfo,
    /// The `SysDataBase` BGM list row playing, set by the host (command 124
    /// "Playing BGM Number"); `None` reads as -1.
    pub playing_bgm: Option<i32>,
    /// The background sounds playing, by channel: what commands 140 and the map loads started
    /// and none stopped. A save holds them, and a load puts them back.
    pub playing_bgs: BTreeMap<i32, SavedBgs>,
    /// Image and text sizes for command 124, measured by the host.
    pub metrics: Metrics,
    /// The screen's color tone (command 151), ticked with the pictures.
    pub screen_tone: ScreenTone,
    /// The map's zoom (command 290, target 2), ticked by the
    /// [`crate::EventRunner`] before the events run.
    pub map_zoom: MapZoom,
    /// The screen shake (command 280), ticked by the
    /// [`crate::EventRunner`] before the map's zoom.
    pub screen_shake: ScreenShake,
    /// The party's sprites (command 270).
    pub party: Party,
    /// Music, background sound and sound effect stops events asked for
    /// (command 140), oldest first, taken by the host for its
    /// [`crate::audio::AudioMixer`].
    pub audio_requests: Vec<AudioRequest>,
    /// Game.dat settings byte 39 is 1: command 140 plays a volume of 0 at
    /// 100 %, set by the host from [`crate::SystemInfo`].
    pub zero_volume_is_full: bool,
    /// How screen transitions are drawn (command 160).
    pub transition: Transition,
    /// The screen frozen or fading (commands 161 / 162), ticked by the
    /// [`crate::EventRunner`] after the windows.
    pub screen_transition: ScreenTransition,
    /// The save files command 221 reads, installed by the host.
    pub saves: Saves,
    /// Routes given by command 201, not yet applied by the
    /// [`crate::EventRunner`], oldest first.
    pub move_routes: Vec<MoveRoute>,
    /// The characters running a forced route, updated by the
    /// [`crate::EventRunner`] each tick; events waiting for a route read it.
    pub routes_running: Vec<RouteTarget>,
    /// The common event command 211 reserved (Game.exe, -1
    /// for none): the [`crate::EventRunner`] starts it as the next main
    /// event, before any marked map event.
    pub reserved_common_event: Option<u32>,
    /// Map event IDs command 211 marked to start, oldest first, not yet
    /// applied by the [`crate::EventRunner`] (Game.exe sets the mark at
    /// once; nothing reads the marks before the runner applies these).
    pub start_requests: Vec<u32>,
    /// Map events move by their move type while a main event runs
    /// (commands 230 / 231, Game.exe; off at boot).
    pub events_move_during_main: bool,
    /// A game has read the mouse with command 123 (device 3): it handles
    /// clicks itself, which a host's own click handling then leaves alone.
    /// Set by the interpreters, cleared by the [`crate::EventRunner`] at the
    /// start of each tick: it tells what the tick just run did, not what the
    /// game once did.
    pub mouse_polled: bool,
    /// The reads of the basic keys (command 123, device 0) the interpreters
    /// made this tick, by source. Set by the interpreters, cleared by the
    /// [`crate::EventRunner`] at the start of each tick.
    pub basic_key_reads: BasicKeyReads,
    /// Developer no-clip (Game.exe's test-play Ctrl): the hero
    /// walks through tiles and solid events, held by the map's edge only.
    /// Set by the host, never saved.
    pub no_clip: bool,
    /// Text files and speech for command 122, installed by the host.
    pub strings: StringServices,
    /// Command 122's keyboard input, which the host answers.
    pub text_input: TextInput,
    /// The map events of the map shown, `(id, name)` in map order, set by
    /// the [`crate::EventRunner`] when the map loads (122's special
    /// commands look them up).
    pub map_event_names: Vec<(u32, String)>,
    /// Erases command 173 asked for, oldest first, applied by the
    /// [`crate::EventRunner`] before anything reads them.
    pub erase_requests: Vec<EraseRequest>,
    /// Moves command 130 gave map events, oldest first, applied by the
    /// [`crate::EventRunner`] before anything reads the events' positions.
    pub event_transfers: Vec<EventTransferRequest>,
    /// Flashes and shakes command 290 gave characters, oldest first,
    /// applied by the [`crate::EventRunner`] before anything steps them.
    pub character_effects: Vec<CharacterEffectRequest>,
    /// Settings command 290 changed on characters (types 7..=16), oldest
    /// first, applied by the [`crate::EventRunner`] with the map at hand.
    pub character_changes: Vec<CharacterChangeRequest>,
    /// The basic keys command 126 lets through, for the hero and for the
    /// choice window.
    pub key_permissions: KeyPermissions,
    /// The encoding of the game's text, whose bytes the message window's
    /// typewriter counts.
    pub text_encoding: WolfEncoding,
    /// The game's adjusted version is below 3.63: the choice window lets
    /// every key through, whatever command 126 set
    /// ([`crate::system_info::CHOICE_KEY_INPUT_VERSION`]); set by the host
    /// from [`crate::SystemInfo::choice_reads_key_input`].
    pub choice_ignores_key_input: bool,
    /// The game's data is below version 2.30: command 126's "Key Input" table releases the
    /// disabled confirm, cancel and sub keys at the source, so the message
    /// window and command 123 miss them too
    /// ([`crate::EventRunner::tick`]); set by the host from
    /// [`crate::SystemInfo::basic_keys_follow_key_input`].
    pub basic_keys_follow_key_input: bool,
    /// The game's data is below version 2.30: its message window writes system variable 12
    /// ("Message Showing?") from the window's open flag at the start of its update, before the
    /// update opens a message the main event queued or closes one, so a parallel event sees a
    /// message one tick after it opens and sees the window closed in the tick after the close
    /// ([`crate::EventRunner::tick`]); set by the host from
    /// [`crate::SystemInfo::message_showing_is_sampled`].
    pub message_showing_is_sampled: bool,
    /// The rows of the choice window as the host drew them, for the mouse
    /// ([`ChoiceHitLayout`]); the host sets it before each tick while a
    /// prompt is open. Without it the mouse cannot hover a row.
    pub choice_hit: Option<ChoiceHitLayout>,
    /// Game.exe's frame step, by which command 180's
    /// wait counts down; set by the host from [`crate::SystemInfo`]. 0
    /// counts as 1.
    pub frame_step: u32,
    /// Command 105 ran: the message window closes, whichever event opened
    /// it. The [`crate::EventRunner`] closes the main event's message
    /// after the parallel events ran and clears this.
    pub close_message_request: bool,
    /// The screen scroll (command 281), ticked by the
    /// [`crate::EventRunner`] with the map's zoom.
    pub screen_scroll: ScreenScroll,
    /// Rectangles of map tiles command 242 overwrote, oldest first, which
    /// the host applies to its map ([`crate::map_edit::TileGrid::overwrite`]).
    pub map_chip_overwrites: Vec<ChipOverwrite>,
    /// The flags command 125 last set for the hero's moves by clicking
    /// (`int_args[0]` as it is: bit 0 click moves, bit 1 the destination
    /// marker, bit 2 clicks through events, bit 4 double-click dash), none
    /// until a game sets them. The host's click handling reads them.
    pub click_move: Option<i32>,
    /// Command 125 with the `0x1000_0000` form pressed Enter (key code 128)
    /// while a keyboard text input was open: the next frame's wait check
    /// ends the input with the text typed so far. Cleared when it is used.
    pub simulated_enter: bool,
    /// Basic keys command 125 simulated with its `flags >> 28 == 0` form
    /// (`flags & 0xF7`: bit 0 Confirm, 1 Cancel, 2 Sub, 4 Down, 5 Left,
    /// 6 Right, 7 Up). The next tick ORs them into the held keys, then
    /// clears them ([`crate::event::EventRunner::tick`]).
    pub simulated_basic_keys: u8,
    /// The tileset ID command 241 last asked for, which the host loads for
    /// the map shown and clears.
    pub tileset_request: Option<u32>,
    /// The passability flags of the map's tileset as command 240 changed
    /// them, and as the tileset loaded. The host rebases it whenever it
    /// loads a tileset and copies the changes into the tileset it draws with.
    pub tile_passability: TilePassability,
    /// The Game.exe save the running game was loaded from (command 220),
    /// which a later save is written over; none for a game that was not
    /// loaded.
    pub loaded_save: NativeBase,
    /// The observer of the commands and variable writes, none by default
    /// ([`crate::trace`]). It takes no part in the world's state: worlds compare equal with
    /// or without one.
    pub trace: TraceHandle,
}

impl EventWorld {
    /// A handle on the game's one generator, the one the variables hold:
    /// event commands, routes, `8_000_000 + x` references and system
    /// variable 110 all draw from and re-seed it.
    pub fn random(&self) -> SharedRandom {
        self.variables.random().share()
    }

    /// Starts the game's generator over as `random`.
    pub fn set_random(&self, random: SeededRandom) {
        self.variables.random().replace(random);
    }

    /// Back to boot values (command 174), keeping what the host
    /// installed: the common events, the saves, the string services, the
    /// measuring of images and text, and the settings it took from the
    /// system information. The databases stay too: the host reloads them.
    pub fn reset_game(&mut self) {
        *self = Self {
            common_events: std::mem::take(&mut self.common_events),
            databases: std::mem::take(&mut self.databases),
            saves: std::mem::take(&mut self.saves),
            strings: std::mem::take(&mut self.strings),
            metrics: self.metrics.clone(),
            zero_volume_is_full: self.zero_volume_is_full,
            text_encoding: self.text_encoding,
            choice_ignores_key_input: self.choice_ignores_key_input,
            basic_keys_follow_key_input: self.basic_keys_follow_key_input,
            message_showing_is_sampled: self.message_showing_is_sampled,
            frame_step: self.frame_step,
            ..Self::default()
        };
    }
}

/// A map event command 173 erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EraseRequest {
    /// The ID of the map event to erase.
    pub event_id: u32,
    /// Frames of the fade; 0 erases on the next map update.
    pub frames: i32,
    /// For the running event itself, the map it runs on: the erase is
    /// dropped when another map is shown.
    pub map_id: Option<u32>,
}

/// A map event command 130 moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventTransferRequest {
    /// The ID of the map event to move.
    pub event_id: u32,
    /// The destination of the event's body, in half tiles. Out of range
    /// values are the runner's to refuse.
    pub x: i32,
    /// The destination's Y position in half tiles.
    pub y: i32,
}

/// System string 33, "`RO` Playing BGM File".
pub const SYSTEM_STRING_PLAYING_BGM: u32 = 33;

/// System string 68, "Current Keyboard Input Text": the text of the
/// keyboard input box (command 122 source 3) while the event waits on it,
/// copied each frame (the system string
/// switch reads it there, case 68).
pub const SYSTEM_STRING_KEYBOARD_INPUT: u32 = 68;

impl EventWorld {
    /// Records the music playing, as events read it: its BGM list row
    /// (`number`, command 124 "Playing BGM Number"; `None` when the music
    /// is not from the list) and its file (system string 33, "`RO` Playing
    /// BGM File"; the name as the list or map settings give it,
    /// provisional).
    pub fn set_playing_bgm(&mut self, number: Option<i32>, file: &str) {
        record_playing_bgm(&mut self.playing_bgm, &mut self.variables, number, file);
    }

    /// Starts map `map_id`'s music as Game.exe's map load does: records it as playing and sets system variables 95 / 96
    /// (`record_bgm_levels`), then 95 once more to the volume the map
    /// gives: a file's volume line (100 without one), or the
    /// list row's volume, 0 reading 100 only under settings byte 39.
    /// Returns the track for the host's mixer;
    /// `None` (and nothing changed) when the map names no music.
    ///
    /// Not modelled: a map whose number stops the music (-1) leaves 95 at
    /// the last volume played.
    pub fn start_map_bgm(&mut self, map_id: u32) -> Option<BgmTrack> {
        let music = map_music(&self.databases, map_id)?;
        let levels = (music.volume, music.pitch);
        let vars = &mut self.variables;
        record_bgm_levels(vars, self.playing_bgm, music.number, &music.file, levels);
        let volume = match music.number {
            Some(_) if music.volume == 0 && self.zero_volume_is_full => 100,
            _ => music.volume,
        };
        vars.system.insert(SYSTEM_BGM_VOLUME, volume);
        self.set_playing_bgm(music.number, &music.file);
        Some(BgmTrack::from_percents(
            music.file,
            music.volume,
            music.pitch,
        ))
    }

    /// Applies map `map_id`'s background sound as Game.exe's map load does ([`map_bgs`]) and
    /// returns what the host's mixer is to carry out, in order.
    ///
    /// A map that says "no change" asks for nothing. Any other map stops every channel but 0
    /// (the fade is [`MAP_BGS_FADE`] frames), then channel 0 stops or plays the map's sound; a
    /// sound already playing there on the same terms is left to play on, so a map load does
    /// not restart it. [`Self::playing_bgs`] follows.
    pub fn start_map_bgs(&mut self, map_id: u32) -> Vec<AudioRequest> {
        let sound = match map_bgs(&self.databases, map_id) {
            MapBgs::Keep => return Vec::new(),
            MapBgs::Stop => None,
            MapBgs::Play(sound) => Some(SavedBgs {
                file: sound.file,
                volume: sound.volume,
                pitch: sound.pitch,
                pan: 0,
                number: sound.number,
            }),
        };
        let stop = BgmChange::Stop { fade: MAP_BGS_FADE };
        let previous = std::mem::take(&mut self.playing_bgs);
        let mut requests: Vec<AudioRequest> = previous
            .keys()
            .filter(|&&channel| channel != 0)
            .map(|&channel| AudioRequest::Bgs {
                channel,
                change: stop.clone(),
            })
            .collect();
        let playing = previous.get(&0);
        match &sound {
            Some(sound)
                if playing.is_some_and(|p| {
                    (&p.file, p.volume, p.pitch) == (&sound.file, sound.volume, sound.pitch)
                }) => {}
            Some(sound) => requests.push(AudioRequest::Bgs {
                channel: 0,
                change: BgmChange::Play {
                    file: sound.file.clone(),
                    volume: sound.volume,
                    pitch: sound.pitch,
                    fade: MAP_BGS_FADE,
                    start: 0,
                    loop_start: 0,
                    pan: sound.pan,
                },
            }),
            None if playing.is_some() => requests.push(AudioRequest::Bgs {
                channel: 0,
                change: stop,
            }),
            None => {}
        }
        if let Some(sound) = sound {
            self.playing_bgs.insert(0, sound);
        }
        requests
    }

    /// The file of transition image `row`: `SysDataBase` type 11
    /// "Transition Types", field 0 "Filename (Monochrome)", as command 160
    /// loads it. `None`
    /// for a missing row or an empty name.
    pub fn transition_image_file(&self, row: i32) -> Option<String> {
        let address = DbAddress {
            type_name: None,
            type_index: TRANSITION_IMAGE_TYPE,
            data_name: None,
            data_index: row,
            field_name: None,
            field_index: 0,
        };
        match self.databases.get(DbKind::System, &address)? {
            DbCell::Str(file) if !file.is_empty() => Some(file),
            _ => None,
        }
    }
}

/// System variables 95 / 96 for music starting at `levels` (volume %,
/// pitch %), from BGM list row `number` or, for `None`, from a file by
/// name; call it before recording the music as playing. Game.exe
///
/// - the list row already playing changes neither;
/// - the file already playing is changed in place:
///   95 and 96 take the levels as given;
/// - other music: [`bgm_volume_percent`] and [`bgm_pitch_percent`] of the
///   levels.
///
/// A stop changes neither.
fn record_bgm_levels(
    variables: &mut VariableStore,
    playing_bgm: Option<i32>,
    number: Option<i32>,
    file: &str,
    (volume, pitch): (i32, i32),
) {
    let (volume, pitch) = match number {
        Some(_) if number == playing_bgm => return,
        None if !file.is_empty() && variables.system_string(SYSTEM_STRING_PLAYING_BGM) == file => {
            (volume, pitch)
        }
        _ => (bgm_volume_percent(volume), bgm_pitch_percent(pitch)),
    };
    variables.system.insert(SYSTEM_BGM_VOLUME, volume);
    variables.system.insert(SYSTEM_BGM_PITCH, pitch);
}

/// Notes in `playing` what a background sound request does: a play puts the sound on its
/// channel, a stop takes the channel (-1: every channel) off. Sound effects change nothing.
fn record_playing_bgs(
    playing: &mut BTreeMap<i32, SavedBgs>,
    request: &AudioRequest,
    number: Option<i32>,
) {
    let AudioRequest::Bgs { channel, change } = request else {
        return;
    };
    match change {
        BgmChange::Play {
            file,
            volume,
            pitch,
            pan,
            ..
        } => {
            playing.insert(
                *channel,
                SavedBgs {
                    file: file.clone(),
                    volume: *volume,
                    pitch: *pitch,
                    pan: *pan,
                    number,
                },
            );
        }
        BgmChange::Stop { .. } if *channel == -1 => playing.clear(),
        BgmChange::Stop { .. } => {
            playing.remove(channel);
        }
    }
}

/// [`EventWorld::set_playing_bgm`] on the parts of a world.
fn record_playing_bgm(
    playing_bgm: &mut Option<i32>,
    variables: &mut VariableStore,
    number: Option<i32>,
    file: &str,
) {
    *playing_bgm = number;
    variables
        .system_strings
        .insert(SYSTEM_STRING_PLAYING_BGM, file.to_owned());
}

/// A command the interpreter skipped: an opcode, or a form of one, that is
/// not implemented.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnsupportedCommand {
    /// The command's opcode.
    pub opcode: u32,
    /// The command's integer arguments.
    pub int_args: Vec<i32>,
    /// The map event running.
    pub scope: EventScope,
    /// The common event the command is in; `None` for the map event's page.
    pub common_event: Option<u32>,
    /// Index of the command in its command list.
    pub index: usize,
}

/// What cancel does in a choice prompt: the high nibble of `102`'s
/// `int_args[0]`. In the Sample Game, `0` comes with a `421` cancel case,
/// `1` with none (the title menu), and `3` on two-choice prompts whose second
/// choice is "Do nothing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceCancel {
    /// Cancel runs the `421` case.
    Branch,
    /// Cancel is ignored.
    Disabled,
    /// Cancel picks choice `i` (0-based).
    AsChoice(usize),
}

impl ChoiceCancel {
    fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Branch,
            1 => Self::Disabled,
            n => Self::AsChoice(usize::try_from(n.saturating_sub(FIRST_CHOICE_CASE)).unwrap_or(0)),
        }
    }
}

/// A `\c[n]` in a choice's text: from the character `from` of the visible text (counted after
/// the codes and the `<C>` / `<R>` tag are dropped) to the end of the row or the next `\c`, the
/// text is drawn in row `row` of `SysDataBase` type 12 "Text Colors".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceColor {
    /// Index of the first character of the visible text the color covers.
    pub from: usize,
    /// Row of `SysDataBase` type 12 "Text Colors" to draw with.
    pub row: i32,
}

/// The `\c[n]` codes of `text`, in order, with where each takes effect among the characters of
/// [`ExpandedText::plain`].
fn choice_colors(text: &ExpandedText) -> Vec<ChoiceColor> {
    let mut colors = Vec::new();
    let mut at: usize = 0;
    for (index, line) in text.lines.iter().enumerate() {
        if index > 0 {
            at = at.saturating_add(1);
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => {
                    at = at.saturating_add(text.chars().count());
                }
                &TextSpan::Format(FormatCode::Color(row)) => {
                    colors.push(ChoiceColor { from: at, row });
                }
                _ => {}
            }
        }
    }
    colors
}

/// An inline icon or image (`\i[n]`, `\img[path]`) in a choice's text: drawn before the
/// character `at` of the visible text (counted as [`ChoiceColor::from`] is), or after the last
/// character when `at` is the text's length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceImage {
    /// Index of the character of the visible text the image comes before.
    pub at: usize,
    /// The icon or image.
    pub image: InlineImage,
}

/// The icons and images of `text`, in order, with where each comes among the characters of
/// [`ExpandedText::plain`].
fn choice_images(text: &ExpandedText) -> Vec<ChoiceImage> {
    let mut images = Vec::new();
    let mut at: usize = 0;
    for (index, line) in text.lines.iter().enumerate() {
        if index > 0 {
            at = at.saturating_add(1);
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => {
                    at = at.saturating_add(text.chars().count());
                }
                TextSpan::Image(image) => images.push(ChoiceImage {
                    at,
                    image: image.clone(),
                }),
                _ => {}
            }
        }
    }
    images
}

/// An open choice prompt.
///
/// Its texts are resolved when it opens, as the message window's are: a variable that changes
/// while the prompt is open does not change a row. The choices of the command stay as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoicePrompt {
    /// The choices shown: those whose text is not empty once substituted. Without their
    /// formatting codes, so that the window measures what it draws.
    pub options: Vec<String>,
    /// The `\c[n]` codes of each of [`Self::options`] ([`ChoiceColor`]); none for a row in the
    /// default color.
    pub colors: Vec<Vec<ChoiceColor>>,
    /// The icons and images of each of [`Self::options`] ([`ChoiceImage`]); none for a row of
    /// plain text.
    pub images: Vec<Vec<ChoiceImage>>,
    /// Index into [`Self::options`].
    pub cursor: usize,
    /// What a cancel does for this prompt.
    pub cancel: ChoiceCancel,
    /// Case number of each shown option.
    cases: Vec<i32>,
    /// Index of the `102` command in the top frame.
    at: usize,
}

/// What the interpreter needs from its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterpreterSignal {
    /// A message is shown ([`EventInterpreter::message`]) until confirm.
    ShowMessage(String),
    /// A choice prompt is open ([`EventInterpreter::choices`]) until a
    /// choice is confirmed or cancel applies.
    ShowChoices {
        /// The option texts.
        choices: Vec<String>,
        /// What a cancel does.
        cancel: ChoiceCancel,
    },
    /// Command 220 loaded a save: the variables, common self
    /// variables and party are restored and the event has ended; the host
    /// moves the hero to `map_id` at tile `(x, y)`, facing `direction`
    /// (numpad), and puts the map `events` back once the map is loaded (only
    /// a Game.exe save holds them). The map's `tiles` are the save's, applied
    /// after the map is built from its file and before the events are put back
    /// (`None` for an engine save, or a stream that takes them from the file). The hero is
    /// given back the opacity the save held, `hero_opacity`.
    GameLoaded {
        /// The ID of the map to move the hero to.
        map_id: u32,
        /// The hero's tile X on that map.
        x: i32,
        /// The hero's tile Y on that map.
        y: i32,
        /// The hero's facing in numpad notation.
        direction: u8,
        /// The map events to put back once the map is loaded.
        events: Vec<SavedEvent>,
        /// The map's tiles as the save holds them, if it does.
        tiles: Option<MapTiles>,
        /// The opacity the save's hero block holds (`None` for an engine save), which the host
        /// gives the hero back.
        hero_opacity: Option<u8>,
        /// The move speed the save's hero block holds (`None` for an engine save), which the host
        /// gives the hero back.
        hero_move_speed: Option<u8>,
        /// The hero's exact half tile, which a Game.exe save holds (`None` for an engine
        /// save: the hero then stands on the tile `x`, `y`).
        hero_half_tile: Option<HalfPoint>,
        /// Where the followers stood (empty for an engine save, which puts them on the hero).
        followers: Vec<FollowerPlace>,
    },
    /// Command 130 on the hero. The host moves the hero, then calls
    /// [`EventInterpreter::resume`] again to continue the event. A map
    /// event's move is not a signal: see [`EventTransferRequest`].
    MapTransfer {
        /// Always [`TRANSFER_TARGET_HERO`].
        target: i32,
        /// The ID of the map to move the hero to.
        map_id: u32,
        /// The destination in half tiles.
        x: i32,
        /// The destination Y in half tiles.
        y: i32,
        /// `int_args[4]`: bits 4..8 are the transition mode, which the
        /// interpreter has started (`16` and `32` in the Sample Game).
        flags: i32,
        /// `int_args[5]` resolved, when it is a numpad direction other
        /// than 5: the facing after the transfer; `None`
        /// keeps the facing.
        direction: Option<u8>,
    },
    /// Command 175 ended the game: the event's list is cleared
    /// and the host quits (Game.exe sets its termination flag).
    ExitGame,
    /// Command 174 sent the game back to the title screen: the
    /// event's list is cleared and the host resets the game to its boot
    /// state (Game.exe clears its running flag, and the main loop then
    /// restarts).
    ReturnToTitle,
    /// The event ran to its end.
    Completed,
}

/// Runs one event's command list at a time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventInterpreter {
    running: Option<RunningEvent>,
    /// Sound effects requested by command 140, oldest first.
    sounds: Vec<SoundEffect>,
    /// Skipped commands not yet taken by the host, oldest first.
    unsupported: Vec<UnsupportedCommand>,
    /// Where skipped commands were reported: `(common event, map event,
    /// index)`, so each place is reported once.
    reported: HashSet<(Option<u32>, Option<EventScope>, usize)>,
    /// Commands run so far, list ends included (Game.exe counts every pass
    /// of its loop).
    executed: u64,
    /// Runs a parallel page or common event: its key reads are of a parallel interpreter.
    parallel: bool,
    /// Runs a parallel map event page (Game.exe flags the interpreter a trigger 2 page pushes
    /// as such), where command 220 cannot load. A parallel common event's
    /// interpreter loads: a poison swamp (a `ParallelAlways` common event) calls its
    /// game over event, whose Retry loads the auto-save, and Game.exe reloads the stage.
    map_page: bool,
    /// The frame stack of the run that ended last, emptied, so that a parallel event starting
    /// again every tick reuses its allocation. Always empty while it is idle, so it takes no
    /// part in comparisons.
    spare_frames: Vec<Frame>,
    /// The page of the map event the next run starts for, as [`CommandTrace::page`] reports it
    /// (0 for a common event). Only the trace reads it.
    trace_page: u32,
    /// Set for the length of a [`Self::resume_to_route`] call: a command 201 then ends the
    /// call once it queued its route, so that the runner can start the route before the next
    /// command reads anything the route's first pass would read.
    yield_routes: bool,
    /// A command 201 ended the call in progress for the runner to start its route.
    route_yielded: bool,
    /// The input of the call a route start ended, with its presses spent as the call spent
    /// them; the call that goes on reads it in place of its own.
    carried_input: Option<ControlInput>,
}

/// How a [`EventInterpreter::resume_to_route`] call ended.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteResume {
    /// The call ended as [`EventInterpreter::resume`] does, with this result.
    Done(Option<InterpreterSignal>),
    /// A command 201 queued a route ([`EventWorld::move_routes`]) and the call stopped right
    /// after it: the runner starts the queued routes, then calls again to go on with the next
    /// command.
    RouteStarted,
}

#[derive(Debug, Clone, PartialEq)]
struct RunningEvent {
    scope: EventScope,
    /// The map event's (or triggered common event's) frame, then one per
    /// common event called.
    frames: Vec<Frame>,
    /// The message shown, waiting for confirm (or kept above a choice prompt).
    message: Option<ShownMessage>,
    /// A message [`EventInterpreter::answer_prompt`] closed, kept for a
    /// choice prompt that follows it.
    closed: Option<ShownMessage>,
    choice: Option<ChoicePrompt>,
    /// Ticks left of a command 180 wait.
    wait: u32,
    /// A command 123 waiting for a key.
    key_wait: Option<KeyInput>,
    /// The code the last command 123 wait answered with, while that key
    /// stays down: a wait does not answer with it again until it is
    /// released.
    consumed_key: Option<i32>,
    /// A command 201 waiting for this character's forced route to end.
    route_wait: Option<RouteTarget>,
    /// A command 202 waiting for every forced route to end.
    all_routes_wait: bool,
    /// A command 122 waiting for its keyboard input.
    text_wait: Option<TextWait>,
    /// A command 281 waiting for its scroll to stop.
    scroll_wait: bool,
}

impl RunningEvent {
    /// Game.exe's checks before each command: a
    /// command 180 wait counts down, and a transition with "(Wait)", a 201
    /// route wait or a 202 wait for every route holds the event. True when
    /// the event's turn ends here.
    fn is_held(&mut self, holds: &Holds<'_>) -> bool {
        // A transition with "(Wait)" holds every interpreter.
        if holds.transition {
            return true;
        }
        if let Some(target) = self.route_wait {
            let pending = holds.move_routes.iter().any(|m| m.target == target);
            if pending || holds.routes_running.contains(&target) {
                return true;
            }
            self.route_wait = None;
        }
        // Game.exe checks the hero, the followers and every map event for a
        // forced route.
        if self.all_routes_wait {
            if !holds.move_routes.is_empty() || !holds.routes_running.is_empty() {
                return true;
            }
            self.all_routes_wait = false;
        }
        // A command 281 with "(Wait)" holds until the scroll stops.
        if self.scroll_wait {
            if holds.scroll_moving {
                return true;
            }
            self.scroll_wait = false;
        }
        // the wait counts down by the frame step and the turn ends.
        if self.wait > 0 {
            self.wait = self.wait.saturating_sub(holds.frame_step);
            return true;
        }
        false
    }

    /// The choice window's frame on the open prompt ([`answer_choice`]):
    /// its sounds join `sounds`, and an answer closes the prompt and the
    /// message above it and jumps to the branch picked. True if answered.
    fn answer_choice(
        &mut self,
        input: &ControlInput,
        window: &ChoiceWindow<'_>,
        sounds: &mut Vec<SoundEffect>,
    ) -> bool {
        // The window reads no keys until the message above it is all shown.
        if window.typewriter_gate
            && self
                .message
                .as_ref()
                .is_some_and(|message| !message.is_complete())
        {
            return false;
        }
        let Some(prompt) = &mut self.choice else {
            return false;
        };
        let filtered;
        let input = match window.keys {
            Some(keys) => {
                filtered = keys.filter_control(input);
                &filtered
            }
            None => input,
        };
        let mouse = window
            .mouse
            .as_ref()
            .map(|rules| rules.frame(prompt.options.len(), input));
        let mut played = Vec::new();
        let target = answer_choice(prompt, input, mouse, &mut played);
        sounds.extend(played.into_iter().filter_map(|n| window.sound(n)));
        let Some(target) = target else {
            return false;
        };
        let at = prompt.at;
        self.choice = None;
        self.message = None;
        if let Some(frame) = self.frames.last_mut() {
            frame.pc = jump_to_case(&frame.commands, at, Some(target));
        }
        true
    }
}

/// What the choice window reads besides the keys.
struct ChoiceWindow<'a> {
    /// The keys command 126 lets through for key input, from version 3.63
    /// ([`crate::system_info::CHOICE_KEY_INPUT_VERSION`]); `None` lets
    /// every key through.
    keys: Option<&'a KeyMask>,
    /// The mouse, when system variable 73 lets the window read it.
    mouse: Option<ChoiceMouse<'a>>,
    /// For system variables 17..=19, the rows of its sounds.
    variables: &'a VariableStore,
    databases: &'a Databases,
    /// Whether the message above the window must be all shown first. Only
    /// the frame that runs the message's typewriter ([`ChoiceWindow::of`],
    /// [`RunningEvent::answer_prompt`]) can wait for it.
    typewriter_gate: bool,
}

impl<'a> ChoiceWindow<'a> {
    /// The window's own frame, after the message above it ran.
    fn of(world: &'a EventWorld) -> Self {
        Self {
            keys: (!world.choice_ignores_key_input).then_some(&world.key_permissions.key_input),
            mouse: ChoiceMouse::of(
                &world.variables,
                (!world.choice_ignores_key_input).then_some(&world.key_permissions.key_input),
                world.choice_hit.as_ref(),
            ),
            variables: &world.variables,
            databases: &world.databases,
            typewriter_gate: true,
        }
    }

    /// The sound system variable `n` names: a row of the sound effect list
    /// when 0 or more (`test edi, edi; js`) whose file is not
    /// empty, played centered on channel -1.
    fn sound(&self, n: u32) -> Option<SoundEffect> {
        let row = self.variables.system_var(n);
        if row < 0 {
            return None;
        }
        let (file, volume, pitch) = list_entry(self.databases, SE_LIST_TYPE, row)?;
        (!file.is_empty()).then(|| SoundEffect {
            channel: -1,
            ..SoundEffect::from_percents(file, volume, pitch, 0.0)
        })
    }
}

/// How the choice window reads the mouse while system variable 73 is 1.
struct ChoiceMouse<'a> {
    /// The rows as the host drew them; none, no row can be hovered.
    layout: Option<&'a ChoiceHitLayout>,
    settings: ChoiceHitSettings,
    /// The clicks count: from version 3.63 command 126's "Key Input" table
    /// lets the mouse through; below it, always.
    clicks: bool,
}

impl<'a> ChoiceMouse<'a> {
    /// The mouse rules, or `None` while system variable 73 is not 1. `keys`
    /// is the "Key Input" table, `None` below version 3.63.
    fn of(
        variables: &VariableStore,
        keys: Option<&KeyMask>,
        layout: Option<&'a ChoiceHitLayout>,
    ) -> Option<Self> {
        (variables.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 1).then(|| Self {
            layout,
            settings: ChoiceHitSettings::of(variables),
            clicks: keys.is_none_or(|keys| keys.mouse),
        })
    }

    /// What the mouse does to a prompt of `options` rows this frame.
    fn frame(&self, options: usize, input: &ControlInput) -> MouseFrame {
        let mouse = input.held.mouse;
        MouseFrame {
            hover: self
                .layout
                .and_then(|layout| layout.option_at((mouse.x, mouse.y), self.settings))
                .filter(|&option| option < options),
            left: self.clicks && input.pressed.mouse.left,
            right: self.clicks && input.pressed.mouse.right,
        }
    }
}

/// The mouse's part of one choice window frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MouseFrame {
    /// The option under the pointer.
    hover: Option<usize>,
    /// A left / right click pressed this frame that counts.
    left: bool,
    right: bool,
}

/// What [`RunningEvent::is_held`] reads of the world.
struct Holds<'a> {
    /// A transition holds the events ([`ScreenTransition::holds_events`]).
    transition: bool,
    move_routes: &'a [MoveRoute],
    routes_running: &'a [RouteTarget],
    /// [`EventWorld::frame_step`], 1 or more.
    frame_step: u32,
    /// A timed scroll is under way ([`ScreenScroll::is_moving`]).
    scroll_moving: bool,
}

impl<'a> Holds<'a> {
    fn of(world: &'a EventWorld) -> Self {
        Self {
            transition: world.screen_transition.holds_events(&world.transition),
            move_routes: &world.move_routes,
            routes_running: &world.routes_running,
            frame_step: world.frame_step.max(1),
            scroll_moving: world.screen_scroll.is_moving(),
        }
    }
}

/// A command 122 keyboard input under way: the
/// variable the text goes to and what the command stored
/// there, which the text is appended to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TextWait {
    dest: i32,
    stored: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    commands: Arc<CommandList>,
    /// Next command to run.
    pc: usize,
    /// Open loops, innermost last.
    loops: Vec<OpenLoop>,
    /// `(C[index], destination)`: the value handed to the caller on return.
    returns: Option<(usize, i32)>,
    /// The common event this frame runs, whose common self variables it
    /// uses; `None` for the map event.
    common_event: Option<u32>,
    /// The map event ID the caller ran under when this frame is a called
    /// map event's page; restored when the frame returns.
    outer_event_id: Option<u32>,
    /// The 213 jumps of `commands` already resolved.
    jumps: JumpCache,
}

impl Frame {
    fn new(commands: Arc<CommandList>, common_event: Option<u32>) -> Self {
        Self {
            commands,
            pc: 0,
            loops: Vec::new(),
            returns: None,
            common_event,
            outer_event_id: None,
            jumps: JumpCache::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenLoop {
    /// Index of the `170` / `179`.
    opener: usize,
    /// Index of the `498`.
    end: usize,
    /// Passes left for a counted loop.
    remaining: Option<i32>,
}

/// Where a branch continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseTarget {
    Case(i32),
    Else,
    Cancel,
}

impl EventInterpreter {
    /// Creates an idle interpreter with nothing to run.
    pub fn new() -> Self {
        Self::default()
    }

    /// An interpreter for a parallel map event page, which cannot load a game (command 220).
    pub fn parallel() -> Self {
        Self {
            parallel: true,
            map_page: true,
            ..Self::default()
        }
    }

    /// An interpreter for a parallel common event: it reads the keys like a parallel page, but
    /// command 220 loads a game in it.
    pub fn parallel_common() -> Self {
        Self {
            parallel: true,
            ..Self::default()
        }
    }

    /// Drops the run in progress with its whole call stack (every frame,
    /// the open message and choice, the waits): the interpreter is idle
    /// again. What it reported and counted stays.
    pub fn purge(&mut self) {
        self.running = None;
        self.spare_frames.clear();
        self.route_yielded = false;
        self.carried_input = None;
    }

    /// Returns whether a command list is being run.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Commands run since the interpreter was made, each list end counted
    /// as one, as Game.exe's loop counts them.
    pub fn executed(&self) -> u64 {
        self.executed
    }

    /// The map event being run, if any.
    pub fn event_id(&self) -> Option<u32> {
        self.running.as_ref().map(|event| event.scope.event_id)
    }

    /// The map and event being run, if any.
    pub fn scope(&self) -> Option<EventScope> {
        self.running.as_ref().map(|event| event.scope)
    }

    /// Frames stacked by the running event (1 while no common event runs).
    pub fn call_depth(&self) -> usize {
        self.running.as_ref().map_or(0, |event| event.frames.len())
    }

    /// Each frame of the running event, outermost first: the common event
    /// it runs (`None` for the map event) and its next command index.
    pub fn call_stack(&self) -> Vec<(Option<u32>, usize)> {
        self.running.as_ref().map_or_else(Vec::new, |event| {
            event
                .frames
                .iter()
                .map(|frame| (frame.common_event, frame.pc))
                .collect()
        })
    }

    /// The message on screen, if any.
    pub fn message(&self) -> Option<&str> {
        self.shown_message().map(|message| message.text.as_str())
    }

    /// The message on screen with its expanded lines (icons and layout
    /// codes), if any.
    pub fn shown_message(&self) -> Option<&ShownMessage> {
        self.running.as_ref()?.message.as_ref()
    }

    /// The open choice prompt, if any.
    pub fn choices(&self) -> Option<&ChoicePrompt> {
        self.running.as_ref()?.choice.as_ref()
    }

    /// Puts the open prompt's cursor on option `option`, without a sound (a
    /// host's own pointing at a row). False without a prompt or such an
    /// option.
    pub fn set_choice_cursor(&mut self, option: usize) -> bool {
        match self
            .running
            .as_mut()
            .and_then(|event| event.choice.as_mut())
        {
            Some(prompt) if option < prompt.options.len() => {
                prompt.cursor = option;
                true
            }
            _ => false,
        }
    }

    /// The sound effects requested since the last call, oldest first.
    pub fn take_sounds(&mut self) -> Vec<SoundEffect> {
        std::mem::take(&mut self.sounds)
    }

    /// The commands skipped since the last call, oldest first. Each place
    /// (a common event's command, or a map event page's) is reported once.
    pub fn take_unsupported(&mut self) -> Vec<UnsupportedCommand> {
        std::mem::take(&mut self.unsupported)
    }

    /// Closes the message on screen without an answer (command 105, run by
    /// any event), so the event goes on at its next [`Self::resume`]. A
    /// choice prompt below it stays open. True if a message was closed.
    pub fn force_close_message(&mut self) -> bool {
        self.running
            .as_mut()
            .is_some_and(|event| event.message.take().is_some())
    }

    /// True while a message or choice prompt waits for an answer.
    pub fn has_prompt(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|event| event.message.is_some() || event.choice.is_some())
    }

    /// Answers the open message or choice prompt with `input`, as Game.exe's
    /// windows do in their own update after the hero's (the choice window
    /// and the message window), without running
    /// any command: the event goes on at its next [`Self::resume`]. True if
    /// the prompt was answered.
    ///
    /// The choice window reads the keys `world`'s command 126 lets through
    /// for key input, and plays the sounds of its system variables
    /// 17..=19 (`answer_choice`); the message window reads every
    /// key.
    pub fn answer_prompt(&mut self, input: &ControlInput, world: &EventWorld) -> bool {
        let Some(event) = self.running.as_mut() else {
            return false;
        };
        // The message window takes a left click as a confirm, wherever it
        // is, when variable 73 allows the mouse; the right click is not read.
        let click = world.variables.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 1
            && input.pressed.mouse.left;
        let pressed = input.pressed.action || input.pressed.cancel || click;
        if event.choice.is_some() {
            // The message above the choices keeps typing; the window waits
            // for it.
            if let Some(message) = &mut event.message {
                message.update_above_choices(pressed);
                self.sounds.extend(message.take_sounds());
            }
            return event.answer_choice(input, &ChoiceWindow::of(world), &mut self.sounds);
        }
        // The message window's frame: its typewriter goes on, a `\!` takes
        // the press, `\^` closes it without one; confirm or cancel answer.
        // Its `\se` sounds play as the draw reaches them.
        if let Some(message) = &mut event.message {
            let closes = message.update(pressed);
            self.sounds.extend(message.take_sounds());
            if closes {
                event.closed = event.message.take();
                return true;
            }
        }
        false
    }

    /// Shows the message on screen at once, up to its next `\!` or its end
    /// ([`ShownMessage::finish_reveal`]); nothing without a message.
    pub fn finish_message_reveal(&mut self) {
        if let Some(message) = self
            .running
            .as_mut()
            .and_then(|event| event.message.as_mut())
        {
            message.finish_reveal();
        }
    }

    /// True while command 123 waits for a key.
    pub fn is_waiting_for_key(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|event| event.key_wait.is_some())
    }

    /// Names the map event page the next [`Self::start`] runs, for [`CommandTrace::page`].
    pub fn set_trace_page(&mut self, page: usize) {
        self.trace_page = u32::try_from(page).unwrap_or(u32::MAX);
    }

    /// Starts `commands` for `scope`'s event (a copy is kept, so the map may
    /// change while it runs), replacing any running event. Nothing runs until
    /// [`Self::resume`].
    pub fn start(&mut self, scope: EventScope, commands: &[EventCommand]) {
        self.start_shared(scope, Arc::new(CommandList::from(commands)));
    }

    /// [`Self::start`] with a command list the caller already holds, which a page that starts
    /// again every tick shares instead of copying.
    pub fn start_shared(&mut self, scope: EventScope, commands: Arc<CommandList>) {
        self.run_frame(scope, Frame::new(commands, None));
    }

    /// Starts common event `event` as the root of a new run (an autorun or
    /// parallel trigger), replacing any running event. It keeps its common
    /// self variables as they are: no arguments are passed. `scope` names the
    /// map event whose self variables `1100000 + n` refer to.
    pub fn start_common(&mut self, scope: EventScope, event: &CommonEventDef) {
        let frame = Frame::new(Arc::clone(&event.commands), Some(event.id));
        self.trace_page = 0;
        self.run_frame(scope, frame);
    }

    fn run_frame(&mut self, scope: EventScope, frame: Frame) {
        let mut frames = std::mem::take(&mut self.spare_frames);
        frames.clear();
        frames.push(frame);
        self.running = Some(RunningEvent {
            scope,
            frames,
            message: None,
            closed: None,
            choice: None,
            wait: 0,
            key_wait: None,
            consumed_key: None,
            route_wait: None,
            all_routes_wait: false,
            text_wait: None,
            scroll_wait: false,
        });
    }

    /// The common event at the root of the run, if it is one (an autorun or
    /// parallel run, not a map event).
    pub fn root_common_event(&self) -> Option<u32> {
        self.running.as_ref()?.frames.first()?.common_event
    }

    /// [`Self::resume`], but a command 201 that queued a route ends the call right after it
    /// ([`RouteResume::RouteStarted`]): Game.exe's setter runs the character's route
    /// (Game.exe's route runner) before the command returns, so the commands that follow in the same tick
    /// must see what the route's first pass did, and the route must see the variables as they
    /// are at the 201. The caller starts [`EventWorld::move_routes`] (the
    /// [`crate::EventRunner`] does) and calls again, until the result is
    /// [`RouteResume::Done`]; the call that goes on reads the input the stopped call had left
    /// instead of its own.
    pub fn resume_to_route(&mut self, input: &ControlInput, world: &mut EventWorld) -> RouteResume {
        self.yield_routes = true;
        let signal = self.resume(input, world);
        self.yield_routes = false;
        if std::mem::take(&mut self.route_yielded) {
            RouteResume::RouteStarted
        } else {
            RouteResume::Done(signal)
        }
    }

    /// Runs commands until one needs the host: a message or choice prompt
    /// (waiting for `input` on later calls), a wait, a key wait, a transfer,
    /// the end of the event, or [`MAX_COMMANDS_PER_RESUME`] commands. While
    /// waiting, calls whose input does not answer return `None`, as do calls
    /// when no event is running.
    ///
    /// A press that answers a message, choice or key wait is spent: commands
    /// run after it in the same call see it held, not pressed.
    #[allow(
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "the interpreter's dispatch loop: one match arm per Game.exe opcode over state shared by every arm (frame, scope, event), not separable without passing all of it"
    )]
    pub fn resume(
        &mut self,
        input: &ControlInput,
        world: &mut EventWorld,
    ) -> Option<InterpreterSignal> {
        // The call a route start ended goes on with the input it had spent. The caller's input is
        // borrowed: it is copied only when a press is spent (or carried) in this call.
        let mut input: Cow<'_, ControlInput> = self
            .carried_input
            .take()
            .map_or(Cow::Borrowed(input), Cow::Owned);
        let event = self.running.as_mut()?;
        // The consumed key is forgotten once it is let go.
        if event
            .consumed_key
            .is_some_and(|code| !key_input::code_is_held(&input, code))
        {
            event.consumed_key = None;
        }
        if event.is_held(&Holds::of(world)) {
            return None;
        }
        let EventWorld {
            variables,
            databases,
            common_events,
            common_selves,
            pictures,
            map_info,
            playing_bgm,
            playing_bgs,
            metrics,
            screen_tone,
            map_zoom,
            screen_shake,
            party,
            audio_requests,
            zero_volume_is_full,
            transition,
            screen_transition,
            saves,
            move_routes,
            routes_running,
            reserved_common_event,
            start_requests,
            events_move_during_main,
            mouse_polled,
            basic_key_reads,
            strings,
            text_input,
            map_event_names,
            erase_requests,
            event_transfers,
            character_effects,
            character_changes,
            key_permissions,
            text_encoding,
            choice_ignores_key_input,
            basic_keys_follow_key_input: _,
            message_showing_is_sampled: _,
            choice_hit,
            frame_step,
            close_message_request,
            screen_scroll,
            map_chip_overwrites,
            click_move,
            simulated_enter,
            simulated_basic_keys,
            tileset_request,
            tile_passability,
            loaded_save,
            no_clip: _,
            trace,
        } = world;
        // The generator the variables hold, for the commands that roll.
        let mut random = variables.random().share();
        // A message dismissed this call (or closed by `answer_prompt`) stays
        // up if a choice follows it.
        let mut dismissed = event.closed.take();
        if event.choice.is_some() {
            // No typewriter runs in this call (the runner's tick does, in
            // `answer_prompt`), so there is nothing to wait for.
            let keys = (!*choice_ignores_key_input).then_some(&key_permissions.key_input);
            let window = ChoiceWindow {
                keys,
                mouse: ChoiceMouse::of(variables, keys, choice_hit.as_ref()),
                variables,
                databases,
                typewriter_gate: false,
            };
            if !event.answer_choice(&input, &window, &mut self.sounds) {
                return None;
            }
            input = Cow::Owned(input.without_presses());
        } else if event.message.is_some() {
            if !input.confirm() {
                return None;
            }
            dismissed = event.message.take();
            input = Cow::Owned(input.without_presses());
        } else if let Some(key) = event.key_wait {
            // the wait reads the keys at the event's turn, and
            // the turn ends there, answered or not.
            if key.reads_basic_keys() {
                basic_key_reads.record(self.parallel, BasicKeyRead::Waiting);
            }
            let code = key.wait_code_except(&input, false, event.consumed_key);
            if code != 0 {
                let frame = event.frames.last_mut()?;
                let mut scope = Scope {
                    vars: variables,
                    common_selves,
                    current_common_event: frame.common_event,
                    event: event.scope,
                    dbs: databases,
                    party,
                    trace: Some(trace),
                };
                scope.set_int(key.dest, code);
                event.key_wait = None;
                event.consumed_key = key.consumes(code).then_some(code);
            }
            return None;
        } else if let Some(wait) = &event.text_wait {
            // system string 68 mirrors the box each frame;
            // the input ends, then the event goes on this frame.
            variables
                .system_strings
                .insert(SYSTEM_STRING_KEYBOARD_INPUT, text_input.typed().to_owned());
            if std::mem::take(simulated_enter) {
                text_input.simulate_enter();
            }
            let answer = text_input.take_answer()?;
            let frame = event.frames.last_mut()?;
            let mut scope = Scope {
                vars: variables,
                common_selves,
                current_common_event: frame.common_event,
                event: event.scope,
                dbs: databases,
                party,
                trace: Some(trace),
            };
            let value = match answer {
                // `\x01` bytes are dropped from the typed text.
                TextInputAnswer::Entered(text) => wait.stored.clone() + &text.replace('\u{1}', ""),
                TextInputAnswer::Cancelled => wait.stored.clone(),
            };
            store_string_result(&mut scope, wait.dest, &value);
            event.text_wait = None;
        }

        for run in 0..MAX_COMMANDS_PER_RESUME {
            // The checks run again before each command (Game.exe loops
            // back to them): a 201 or 202 wait, a 162 with "(Wait)" or a
            // 180 holds the event as soon as it is set.
            let holds = Holds {
                transition: screen_transition.holds_events(transition),
                move_routes,
                routes_running,
                frame_step: (*frame_step).max(1),
                scroll_moving: screen_scroll.is_moving(),
            };
            if run > 0 && event.is_held(&holds) {
                return None;
            }
            charge_commands(&mut self.executed, variables, 1);
            let depth = event.frames.len();
            let Some(frame) = event.frames.last_mut() else {
                if let Some(ended) = self.running.take() {
                    self.spare_frames = ended.frames;
                }
                return Some(InterpreterSignal::Completed);
            };
            let commands = Arc::clone(&frame.commands);
            let Some(command) = commands.get(frame.pc) else {
                return_from_frame(event, variables, common_selves, databases, party, trace);
                continue;
            };
            let at = frame.pc;
            frame.pc = frame.pc.saturating_add(1);
            let carried = dismissed.take();
            let location = (frame.common_event, event.scope, at);
            let mut scope = Scope {
                vars: variables,
                common_selves,
                current_common_event: frame.common_event,
                event: event.scope,
                dbs: databases,
                party,
                trace: Some(trace),
            };
            crate::crash_context::record(
                event.scope.map_id,
                event.scope.event_id,
                frame.common_event,
                at,
                command.command_type,
                depth,
            );
            if trace.is_on() {
                trace.command(&CommandTrace {
                    event: event.scope.event_id,
                    page: self.trace_page,
                    common_event: frame.common_event,
                    code: i32::try_from(command.command_type).unwrap_or(i32::MAX),
                    ip: u32::try_from(at).unwrap_or(u32::MAX),
                    args: &command.int_args,
                });
            }
            log::trace!(
                target: "wolf_vm",
                "run={} map={} evt={} ce={:?} line={} op={}",
                self.executed,
                event.scope.map_id,
                event.scope.event_id,
                frame.common_event,
                at,
                command.command_type
            );
            let supported = match command.command_type {
                OPCODE_MESSAGE => {
                    let raw = command.str_args.first().map_or("", |s| s.as_str());
                    // the face line's number goes to system
                    // variable 0 as the line is dropped.
                    if let Some(face) = face_id(raw) {
                        scope.vars.system.insert(SYSTEM_FACE_GRAPHIC_INDEX, face);
                    }
                    let message = scope.message(raw, *text_encoding, *frame_step);
                    let text = message.text.clone();
                    // System string 25 holds the text shown as Game.exe compiles it (the
                    // message controls as markers), for the game's own message window to copy.
                    scope
                        .vars
                        .set_system_string(SYSTEM_STRING_MESSAGE_TEXT, message.lines.compiled());
                    // a 101 whose next command is a 102 sets
                    // that one up at once: the message and the
                    // choice window are open together.
                    if let Some(next) = commands.get(at.saturating_add(1))
                        && next.command_type == OPCODE_CHOICES
                        && let Some(prompt) = choice_prompt(next, at.saturating_add(1), &mut scope)
                    {
                        frame.pc = at.saturating_add(2);
                        let signal = InterpreterSignal::ShowChoices {
                            choices: prompt.options.clone(),
                            cancel: prompt.cancel,
                        };
                        event.message = Some(message);
                        event.choice = Some(prompt);
                        return Some(signal);
                    }
                    event.message = Some(message);
                    return Some(InterpreterSignal::ShowMessage(text));
                }
                OPCODE_CHOICES => {
                    let Some(prompt) = choice_prompt(command, at, &mut scope) else {
                        frame.pc = jump_to_case(&commands, at, None);
                        continue;
                    };
                    let signal = InterpreterSignal::ShowChoices {
                        choices: prompt.options.clone(),
                        cancel: prompt.cancel,
                    };
                    event.message = carried;
                    event.choice = Some(prompt);
                    return Some(signal);
                }
                OPCODE_CONDITION => {
                    let target = evaluate_condition(command, &scope);
                    frame.pc = jump_to_case(&commands, at, target);
                    true
                }
                OPCODE_STRING_CONDITION => {
                    let target = evaluate_string_condition(command, &scope);
                    frame.pc = jump_to_case(&commands, at, target.flatten());
                    target.is_some()
                }
                OPCODE_VARIABLE => {
                    let done = apply_variable_operation(command, &mut scope, &mut random);
                    sync_hero_info(map_info, scope.vars);
                    done
                }
                OPCODE_STRING
                    if command.int_args.get(1).copied().unwrap_or(0) & 0x0F
                        == STRING_SOURCE_KEYBOARD =>
                {
                    match open_text_input(command, &mut scope) {
                        Some((wait, request)) => {
                            event.text_wait = Some(wait);
                            text_input.open(request);
                            *simulated_enter = false;
                            // The input holds the event from this frame on.
                            return None;
                        }
                        None => false,
                    }
                }
                OPCODE_STRING => {
                    let sources = StringSources {
                        common_events,
                        map_events: map_event_names,
                        host: strings,
                        map: map_info,
                        this_event: Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
                        pictures,
                    };
                    charge_commands(
                        &mut self.executed,
                        scope.vars,
                        string_operation_cost(command),
                    );
                    apply_string_operation(command, &mut scope, &sources)
                }
                OPCODE_KEY_INPUT => {
                    let decoded = KeyInput::decode(&command.int_args, |raw| scope.get_int(raw));
                    *mouse_polled |= decoded.as_ref().is_some_and(KeyInput::reads_mouse);
                    if let Some(key) = decoded.as_ref().filter(|key| key.reads_basic_keys()) {
                        let read = if key.wait {
                            BasicKeyRead::Waiting
                        } else {
                            BasicKeyRead::Polled
                        };
                        basic_key_reads.record(self.parallel, read);
                    }
                    match decoded {
                        // Game.exe sets the wait and returns 1; the next
                        // check reads the keys at once and
                        // ends the turn, answered or not.
                        Some(key) if key.wait => {
                            let code = key.wait_code_except(&input, true, event.consumed_key);
                            if code == 0 {
                                event.key_wait = Some(key);
                            } else {
                                scope.set_int(key.dest, code);
                                event.consumed_key = key.consumes(code).then_some(code);
                            }
                            return None;
                        }
                        Some(key) => {
                            scope.set_int(key.dest, key.poll(&input));
                            true
                        }
                        None => {
                            // Read as "no key", so polling loops go on.
                            if let Some(&dest) = command.int_args.first() {
                                scope.set_int(dest, 0);
                            }
                            false
                        }
                    }
                }
                OPCODE_VARIABLE_PLUS => {
                    let sources = InfoSources {
                        map: map_info,
                        this_event: Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
                        common_event: frame.common_event,
                        playing_bgm: *playing_bgm,
                        playing_bgs,
                        pictures,
                        metrics: metrics.get(),
                        screen: ScreenSpace::new(map_info, map_zoom),
                        mouse: input.held.mouse,
                        mouse_before: input.previous.mouse,
                    };
                    *mouse_polled |= reads_mouse_info(command);
                    let done = apply_info_operation(command, &mut scope, &sources);
                    sync_hero_info(map_info, scope.vars);
                    done
                }
                OPCODE_PICTURE => match picture_command(command, &scope, map_info.compat) {
                    Some(picture) => {
                        // A text picture takes system variable 11 as it is shown.
                        pictures.set_text_typewriter(Typewriter {
                            speed: scope.vars.system_var(SYSTEM_PICTURE_TEXT_SPEED),
                            encoding: *text_encoding,
                            frame_step: (*frame_step).max(1),
                            open_delay: 0,
                        });
                        pictures.apply_measured(picture, metrics.get());
                        true
                    }
                    None => false,
                },
                OPCODE_EFFECT => {
                    if let Some(effect) = effect_command(command, &scope, (*frame_step).max(1)) {
                        pictures.apply(effect);
                        true
                    } else if let Some(reset) = screen_effect_command(command) {
                        if reset {
                            pictures.reset_effects();
                        }
                        true
                    } else if let Some([x, y, percent, frames]) = map_zoom_command(command, &scope)
                    {
                        map_zoom.change(x, y, percent, frames);
                        true
                    } else if map_effect_ignored(command) {
                        // Another map effect type: accepted, nothing changes.
                        true
                    } else if let Some(found) =
                        character_effect_command(command, &scope, event.scope)
                    {
                        // A character that is not there takes nothing.
                        if let Some((target, effect)) = found {
                            match effect {
                                CharacterCommand::Effect(effect) => {
                                    character_effects
                                        .push(CharacterEffectRequest { target, effect });
                                }
                                CharacterCommand::Change(change) => {
                                    character_changes
                                        .push(CharacterChangeRequest { target, change });
                                }
                            }
                        }
                        true
                    } else {
                        false
                    }
                }
                OPCODE_KEY_PERMISSIONS => {
                    key_permissions.apply_with(&command.int_args, |arg| scope.get_int(arg))
                }
                OPCODE_CLICK_MOVE => {
                    // Game.exe dispatches on the top nibble of the first
                    // argument: 0 sets the click-move flags, 1 simulates a
                    // key press (the second argument is the key code, 128
                    // being Enter) and leaves the flags alone.
                    match command.int_args.first().copied() {
                        None => false,
                        Some(flags) => {
                            match flags.cast_unsigned() >> 28 {
                                0 => {
                                    *click_move = Some(flags);
                                    // Low byte is the key mask; bit 3 is no key.
                                    *simulated_basic_keys = u8::try_from(flags & 0xF7).unwrap_or(0);
                                }
                                1 => {
                                    let key = command.int_args.get(1).map(|&k| scope.get_int(k));
                                    if key == Some(KEY_CODE_ENTER) && text_input.request().is_some()
                                    {
                                        *simulated_enter = true;
                                    }
                                }
                                _ => {}
                            }
                            true
                        }
                    }
                }
                OPCODE_CHANGE_TILE_PASSABILITY => {
                    // The flags are read raw; the target resolves a variable
                    // reference. A command short of its arguments does nothing.
                    if let [raw_target, raw_flags, ..] = command.int_args.as_slice() {
                        tile_passability.change(
                            *raw_target,
                            scope.get_int(*raw_target),
                            *raw_flags,
                        );
                    }
                    true
                }
                OPCODE_CHANGE_TILESET => {
                    let tileset = command.int_args.first().map(|&raw| scope.get_int(raw));
                    *tileset_request = tileset.and_then(|id| u32::try_from(id).ok());
                    tileset_request.is_some()
                }
                OPCODE_SCREEN_SHAKE => match screen_shake_command(command, &scope) {
                    Some(ShakeCommand::Start {
                        horizontal,
                        strength,
                        speed,
                        frames,
                    }) => {
                        screen_shake.start(horizontal, strength, speed, frames);
                        true
                    }
                    Some(ShakeCommand::Stop) => {
                        screen_shake.stop();
                        true
                    }
                    None => false,
                },
                OPCODE_DATABASE => {
                    let done = apply_database_operation(command, &mut scope, map_info.compat);
                    sync_hero_info(map_info, scope.vars);
                    done
                }
                OPCODE_DB_QUERY => apply_database_operation(command, &mut scope, map_info.compat),
                OPCODE_DB_DYNAMIC_ROW => apply_dynamic_rows(command, &mut scope),
                OPCODE_DB_FILE_IO => apply_database_file_io(command, &mut scope, strings),
                OPCODE_DB_TEMP_EDIT => apply_temp_db_edit(command, &mut scope),
                OPCODE_NETWORK => {
                    // No network: the status reads 0, as when nothing was
                    // transferred.
                    if let Some(&dest) = command.int_args.get(1) {
                        scope.set_int(dest, 0);
                    }
                    true
                }
                OPCODE_TRANSFER => {
                    match transfer_signal(command, &scope, scope.databases(), map_info.map_id) {
                        // a hero transfer runs again next frame
                        // while a transition draws.
                        Some(Transfer::Move(InterpreterSignal::MapTransfer {
                            target: TRANSFER_TARGET_HERO,
                            ..
                        })) if screen_transition.is_running() => {
                            frame.pc = at;
                            return None;
                        }
                        // The handler returns 1, and a hero transfer sets the
                        // one-frame wait, which the
                        // next check spends: the turn ends here, and the event
                        // goes on next frame on the new map.
                        Some(Transfer::Move(signal)) => {
                            if let InterpreterSignal::MapTransfer {
                                target,
                                map_id,
                                x,
                                y,
                                ..
                            } = &signal
                            {
                                log::info!(
                                    target: "wolf_xfer",
                                    "Map transfer: target {target} Map {} -> Map {map_id} at half ({x}, {y})",
                                    map_info.map_id
                                );
                            }
                            if let Some(wait) = transfer_transition(command) {
                                screen_transition.start_map_transfer(transition, wait);
                            }
                            return Some(signal);
                        }
                        // A map event's move has no wait and no map change:
                        // the runner places its actor, and the next command
                        // runs at once.
                        Some(Transfer::Event(request)) => {
                            event_transfers.push(request);
                            true
                        }
                        Some(Transfer::Nobody) => true,
                        None => false,
                    }
                }
                OPCODE_SOUND => {
                    match sound_command(command, &scope, scope.databases(), *zero_volume_is_full) {
                        Some(Sound::Effect(sound)) => {
                            self.sounds.push(sound);
                            true
                        }
                        Some(Sound::Music(change, number)) => {
                            let file = match &change {
                                BgmChange::Play {
                                    file,
                                    volume,
                                    pitch,
                                    ..
                                } => {
                                    let levels = (*volume, *pitch);
                                    record_bgm_levels(
                                        scope.vars,
                                        *playing_bgm,
                                        number,
                                        file,
                                        levels,
                                    );
                                    file.clone()
                                }
                                BgmChange::Stop { .. } => String::new(),
                            };
                            record_playing_bgm(playing_bgm, scope.vars, number, &file);
                            audio_requests.push(AudioRequest::Bgm(change));
                            true
                        }
                        Some(Sound::Background(request, number)) => {
                            record_playing_bgs(playing_bgs, &request, number);
                            audio_requests.push(request);
                            true
                        }
                        Some(Sound::Request(request)) => {
                            audio_requests.push(request);
                            true
                        }
                        Some(Sound::Nothing) => true,
                        None => false,
                    }
                }
                OPCODE_SCREEN_TONE => match screen_tone_command(command, &scope) {
                    Some((flash, percent, frames)) => {
                        if flash {
                            screen_tone.flash(percent, frames);
                        } else {
                            screen_tone.change(percent, frames);
                        }
                        // Game.exe returns 1 on every path: the event
                        // goes on in the same frame.
                        true
                    }
                    None => false,
                },
                // Game.exe returns 1: the event goes on.
                OPCODE_PARTY => apply_party_command(command, &mut scope, character_changes),
                OPCODE_PREPARE_TRANSITION | OPCODE_EXECUTE_TRANSITION => {
                    let started = if command.command_type == OPCODE_PREPARE_TRANSITION {
                        screen_transition.prepare()
                    } else {
                        screen_transition.execute(transition)
                    };
                    if !started {
                        // A transition is drawing: Game.exe returns 0,
                        // and the command runs again next frame.
                        frame.pc = at;
                        return None;
                    }
                    // Started, the handler returns 1 and the event goes on
                    // A 162 with "(Wait)" holds it at the next
                    // command's check.
                    true
                }
                OPCODE_TRANSITION => match transition_command(command, &scope) {
                    Some((kind, frames, wait)) => {
                        // Game.exe stores the settings and returns 1.
                        transition.set(kind, frames, wait);
                        true
                    }
                    None => false,
                },
                OPCODE_MOVE_ROUTE => match (&command.route, command.int_args.first()) {
                    (Some(route), Some(&raw)) => {
                        if let Some(target) = route_target(scope.get_int(raw), event.scope) {
                            if route.flags & ROUTE_WAIT != 0 {
                                event.route_wait = Some(target);
                            }
                            move_routes.push(MoveRoute {
                                target,
                                route: route.clone(),
                                common_event: frame.common_event,
                            });
                            self.route_yielded = self.yield_routes;
                        }
                        // Game.exe returns 1: the event goes on, held at
                        // the next command's check by a wait.
                        true
                    }
                    _ => false,
                },
                OPCODE_WAIT_ROUTES => {
                    // Game.exe sets the flag and returns 1; the next
                    // command's check holds the event while a
                    // route runs.
                    event.all_routes_wait = true;
                    true
                }
                OPCODE_RESERVE_EVENT => match command.int_args.first() {
                    Some(&raw) => {
                        let target = scope.get_int(raw);
                        let count = common_events.len();
                        match event_target(target, frame.common_event, count) {
                            EventTarget::MapEvent(id) => start_requests.push(id),
                            EventTarget::CommonEvent(id) => *reserved_common_event = Some(id),
                            EventTarget::None => {}
                        }
                        // Game.exe returns 1 on every path.
                        true
                    }
                    None => false,
                },
                OPCODE_EVENTS_MOVE_ON | OPCODE_EVENTS_MOVE_OFF => {
                    // Game.exe returns 1: the event goes on.
                    *events_move_during_main = command.command_type == OPCODE_EVENTS_MOVE_ON;
                    true
                }
                // Game.exe returns 1, and the caller
                // steps on in the same frame.
                OPCODE_READ_SAVE => {
                    let read = read_save_command(command, &mut scope, saves);
                    if read {
                        charge_commands(&mut self.executed, scope.vars, READ_SAVE_COMMAND_COST);
                    }
                    read
                }
                OPCODE_WRITE_SAVE => {
                    // Game.exe returns 1: the event goes on.
                    if write_save_command(command, &scope, saves) {
                        charge_commands(&mut self.executed, scope.vars, WRITE_SAVE_COMMAND_COST);
                        true
                    } else {
                        false
                    }
                }
                OPCODE_SAVE_LOAD => match command.int_args[..] {
                    [SAVE_MODE_SAVE, file, ..] => {
                        let (slot, path) = save_target(&scope, file);
                        // The frame's own common self variables are in
                        // `common_selves` too.
                        let data = SaveData {
                            native_base: loaded_save.clone(),
                            events: saved_events(map_info),
                            camera: Some((
                                map_info.camera.0.saturating_mul(4),
                                map_info.camera.1.saturating_mul(4),
                            )),
                            tiles: map_tiles(map_info),
                            tileset: map_info.grid.tileset.clone(),
                            event_pages: map_info.pages.clone(),
                            cdb: databases.variable_records(),
                            pictures: Some(pictures.restorable()),
                            variables: variables.clone(),
                            common_selves: common_selves.clone(),
                            party: party.clone(),
                            map_id: map_info.map_id,
                            position: (map_info.hero.position.x / 2, map_info.hero.position.y / 2),
                            direction: map_info.hero.direction,
                            bgm_number: *playing_bgm,
                            bgm_file: variables
                                .system_string(SYSTEM_STRING_PLAYING_BGM)
                                .to_owned(),
                            bgm_levels: None,
                            bgs: playing_bgs.clone(),
                            screen_tone: Some(*screen_tone),
                            map_zoom: Some(*map_zoom),
                            bank_capacities: databases.bank_capacities(),
                            hero_opacity: None,
                            hero_move_speed: Some(map_info.hero.move_speed),
                            hero_half_tile: Some(map_info.hero.position),
                            followers: map_info.followers.clone(),
                        };
                        saves.save(slot, &path, &data);
                        // Game.exe returns 1 on every path.
                        true
                    }
                    [SAVE_MODE_LOAD, _, ..] if self.map_page => {
                        // an error window; nothing loads.
                        report(&mut self.unsupported, &mut self.reported, command, location);
                        true
                    }
                    [SAVE_MODE_LOAD, file, ..] => {
                        let (slot, path) = save_target(&scope, file);
                        // A missing save loads nothing, and the event goes
                        // on.
                        let Some(data) = saves.load(slot, &path) else {
                            continue;
                        };
                        let signal = InterpreterSignal::GameLoaded {
                            map_id: data.map_id,
                            x: data.position.0,
                            y: data.position.1,
                            direction: data.direction,
                            events: data.events.clone(),
                            tiles: data.tiles.clone(),
                            hero_opacity: data.hero_opacity,
                            hero_move_speed: data.hero_move_speed,
                            hero_half_tile: data.hero_half_tile,
                            followers: data.followers.clone(),
                        };
                        let music = load_music(&data, databases);
                        let number = data.bgm_number;
                        let sounds = load_bgs(&data);
                        data.bgs.clone_into(playing_bgs);
                        loaded_save.clone_from(&data.native_base);
                        restore_save(
                            data,
                            slot,
                            variables,
                            common_selves,
                            party,
                            databases,
                            pictures,
                            screen_tone,
                            map_zoom,
                        );
                        let (number, file) = match &music {
                            BgmChange::Play { file, .. } => (number, file.clone()),
                            BgmChange::Stop { .. } => (None, String::new()),
                        };
                        record_playing_bgm(playing_bgm, variables, number, &file);
                        audio_requests.push(AudioRequest::Bgm(music));
                        audio_requests.extend(sounds);
                        // the screen freezes and a
                        // transition (162) starts; the main event's list is
                        // cleared.
                        screen_transition.prepare();
                        screen_transition.execute(transition);
                        // A loaded game never resumes mid-command or
                        // mid-subroutine: the call stack goes with the
                        // run, and what was reserved to start next (a
                        // common event, map events) does not outlive the
                        // game that reserved it.
                        *reserved_common_event = None;
                        start_requests.clear();
                        self.purge();
                        return Some(signal);
                    }
                    _ => false,
                },
                OPCODE_WAIT => {
                    let ticks = command
                        .int_args
                        .first()
                        .map_or(0, |&raw| scope.get_int(raw));
                    // Game.exe sets the count and returns 1; the next
                    // command's check counts it down.
                    if let Ok(ticks) = u32::try_from(ticks) {
                        event.wait = ticks;
                    }
                    // A `Wait 0` sets no count, so the next command's check does
                    // not yield and execution goes on in the same frame (Game.exe
                    // yields only when the count is above 0).
                    true
                }
                OPCODE_CALL | OPCODE_CALL_BY_NAME if depth >= MAX_CALL_DEPTH => {
                    // Past the call stack's depth no frame is pushed; the
                    // command is understood, not an unsupported one.
                    true
                }
                OPCODE_CALL_BY_NAME if !named_event_exists(command, &scope, common_events) => {
                    // a name that matches no common event is
                    // passed over without an error.
                    true
                }
                OPCODE_CALL
                    if let Some(page) = map_event_call(
                        command,
                        &scope,
                        map_info,
                        Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
                    ) =>
                {
                    // A page of a map event: its commands run as a subroutine
                    // in the caller's scope. An event or page the map does
                    // not have is passed over without an error.
                    // Its `This Event` is the callee, and so is that of any
                    // common event it calls, until the frame returns.
                    if let Some((callee, commands)) = page {
                        let mut called = Frame::new(commands, None);
                        called.outer_event_id = Some(event.scope.event_id);
                        event.scope.event_id = callee;
                        event.frames.push(called);
                    }
                    true
                }
                OPCODE_CALL | OPCODE_CALL_BY_NAME => {
                    let call = call_frame(command, &scope, frame.common_event, common_events);
                    let found = call.is_some();
                    event
                        .frames
                        .extend(call.map(|call| call.enter(common_selves)));
                    found
                }
                OPCODE_ABORT => {
                    frame.pc = commands.len();
                    true
                }
                OPCODE_OVERWRITE_MAP_CHIPS => {
                    // Applied to the snapshot at once: the commands that follow
                    // in this tick read the new tiles; the host's map follows
                    // at the end of the tick.
                    if let Some(overwrite) = overwrite_command(command, &scope) {
                        Arc::make_mut(&mut map_info.grid).apply_overwrite(&overwrite);
                        map_chip_overwrites.push(overwrite);
                    }
                    command.int_args.len() >= OVERWRITE_ARGS
                }
                OPCODE_SCROLL_SCREEN => {
                    let applied = scroll_screen(command, &scope, screen_scroll);
                    // The hold starts at the next command's checks.
                    event.scroll_wait = applied == Some(true);
                    applied.is_some()
                }
                OPCODE_FORCE_CLOSE_MESSAGE => {
                    // Game.exe closes the one message window, whoever
                    // opened it: this event's is dropped here, the main
                    // event's by the runner.
                    event.message = None;
                    *close_message_request = true;
                    variables.system.insert(SYSTEM_MESSAGE_SHOWING, 0);
                    true
                }
                OPCODE_FORCE_CLOSE_CHOICE => {
                    event.choice = None;
                    event.message = None;
                    event.closed = None;
                    event.key_wait = None;
                    true
                }
                OPCODE_RETURN_TO_TITLE => {
                    // the list is cleared as an end marker
                    // does; the host restarts the game.
                    if event.text_wait.is_some() {
                        text_input.close();
                        *simulated_enter = false;
                    }
                    self.running = None;
                    return Some(InterpreterSignal::ReturnToTitle);
                }
                OPCODE_STOP_NON_PIC | OPCODE_RESUME_NON_PIC => {
                    // Game.exe only flips the flag
                    // which nothing in the core reads.
                    true
                }
                OPCODE_END_GAME => {
                    // the list is cleared as an end marker does,
                    // then the termination flag is set.
                    self.running = None;
                    return Some(InterpreterSignal::ExitGame);
                }
                OPCODE_ERASE_EVENT => match erase_command(command, &scope) {
                    Some(EraseTarget::Other(request)) => {
                        erase_requests.extend(request);
                        // Game.exe moves past the command; the turn ends.
                        return None;
                    }
                    Some(EraseTarget::This(request)) => {
                        erase_requests.push(request);
                        // The end marker, as command 172 runs it.
                        frame.pc = commands.len();
                        true
                    }
                    Some(EraseTarget::NoEvent) => {
                        // No map event to erase: Game.exe leaves the command
                        // to run again next frame (and shows an error when a
                        // common event runs it).
                        frame.pc = at;
                        report(&mut self.unsupported, &mut self.reported, command, location);
                        return None;
                    }
                    None => false,
                },
                OPCODE_JUMP_TO_LABEL => {
                    run_jump(frame, at, command, &scope);
                    true
                }
                OPCODE_LOOP => {
                    open_loop(frame, at, None);
                    true
                }
                OPCODE_LOOP_COUNT => {
                    let count = command
                        .int_args
                        .first()
                        .map_or(0, |&raw| scope.get_int(raw));
                    open_loop(frame, at, Some(count));
                    true
                }
                OPCODE_LOOP_BREAK => {
                    if let Some(open) = frame.loops.pop() {
                        frame.pc = open.end.saturating_add(1);
                    }
                    true
                }
                OPCODE_LOOP_END => {
                    close_loop(frame, at);
                    true
                }
                OPCODE_LOOP_CONTINUE => {
                    while frame.loops.last().is_some_and(|open| open.end < at) {
                        frame.loops.pop();
                    }
                    if let Some(end) = frame.loops.last().map(|open| open.end) {
                        // Leaves past the end on the last pass.
                        frame.pc = end.saturating_add(1);
                        close_loop(frame, end);
                    }
                    true
                }
                OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL => {
                    // The end of the case body that ran: skip the others.
                    frame.pc = jump_to_case(&commands, at, None);
                    true
                }
                OPCODE_BLANK
                | OPCODE_COMMENT
                | OPCODE_LEGACY_COMMENT
                | OPCODE_DEBUG_TEXT
                | OPCODE_CLEAR_DEBUG_TEXT
                | OPCODE_BRANCH_END
                | OPCODE_LABEL
                | OPCODE_CHECKPOINT
                | OPCODE_PRO_INIT
                | OPCODE_PRO_SAVE_THUMBNAIL
                | OPCODE_PRO_SKIP_MARKER => true,
                _ => false,
            };
            if !supported {
                report(&mut self.unsupported, &mut self.reported, command, location);
            }
            if self.route_yielded {
                self.carried_input = Some(input.into_owned());
                return None;
            }
        }
        None
    }
}

/// Shows the hero's position, height and moving flag, as an event's writes to the character
/// variables set them, to the map info that character queries read: the queries after the write
/// in the same tick see it. Without a write waiting, the runner's own view stands.
fn sync_hero_info(map_info: &mut MapInfo, vars: &VariableStore) {
    if !vars.has_hero_writes() {
        return;
    }
    let hero = &mut map_info.hero;
    hero.position = HalfPoint {
        x: vars.hero.position.0,
        y: vars.hero.position.1,
    };
    hero.lift = vars.hero.height;
    hero.moving = vars.system_var(SYSTEM_HERO_MOVING) != 0;
}

/// The event a command 210 calls or a command 211 reserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventTarget {
    /// A map event: 211 marks it to start; 210 runs its
    /// page ([`map_event_call`]).
    MapEvent(u32),
    /// A common event: 211 runs it as the next main event,
    /// 210 calls it.
    CommonEvent(u32),
    None,
}
