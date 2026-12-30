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
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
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
    DirectionCodes, DirectionState, HeldFrames, InputSnapshot, KeyboardKeys, MouseState, WaitCodes,
};
use crate::key_input::{self, BasicKeyRead, BasicKeyReads, KeyInput};
use crate::key_permissions::{KeyMask, KeyPermissions};
use crate::map_edit::{ChipOverwrite, literal_chip_slot, slot_tile};
use crate::map_info::{CharacterLookup, FollowerPlace, MapInfo};
use crate::message::{ShownMessage, Typewriter, face_id, message_body};
use crate::parallel::NO_MAP_EVENT;
use crate::party::Party;
use crate::picture::{
    Anchor, AttachOp, BlendMode, Metrics, PictureAction, PictureAttach, PictureChange,
    PictureCommand, PictureMetrics, PictureSource, Pictures, SAME,
};
use crate::picture_effect::{PatternMode, PictureEffect, PictureFilter};
use crate::random::{RandomSource, SeededRandom, SharedRandom, TapeRandom};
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
    SYSTEM_ALLOW_MOUSE_ON_WINDOWS, SYSTEM_BASE_FONT_SIZE, SYSTEM_CHOICE_CANCEL_SE,
    SYSTEM_CHOICE_CONFIRM_SE, SYSTEM_CHOICE_CURSOR_SE, SYSTEM_FACE_GRAPHIC_INDEX,
    SYSTEM_INITIAL_CHOICE, SYSTEM_MESSAGE_SPEED, SYSTEM_MESSAGE_WAIT, SYSTEM_MOUSE_X,
    SYSTEM_MOUSE_Y, SYSTEM_NEXT_PICTURE_NEAREST, SYSTEM_PICTURE_TEXT_SPEED, SYSTEM_RUBY_FONT_SIZE,
    SYSTEM_SE_MASTER_VOLUME, SYSTEM_STRING_CHOICE_COUNT, SYSTEM_STRING_FIRST_CHOICE,
    SYSTEM_TILE_SIZE, is_read_only_system,
};
use crate::text_codes::{
    Align, ExpandedText, FormatCode, InlineImage, LayoutCode, TextSpan, encode_markers, expand,
    expand_in_era, expand_regex_values, expand_values,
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

mod running;
use self::running::*;
mod anomaly;
mod dispatch;
mod world;
pub use self::anomaly::*;
pub use self::running::FrameSource;
pub use self::world::*;
mod persist;

/// The first command code the interpreter dispatches; every code below it is a silent no-op.
pub const OPCODE_FIRST_DISPATCHED: u32 = 101;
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
/// Command 141: the obsolete audio command. `Game.exe` (`v3.691`) shows an
/// "unsupported command" dialog and goes on, so here it is a no-op.
pub const OPCODE_AUDIO_LEGACY_DIALOG: u32 = 141;
/// Command 256: the v3.x temporary database file save / load (`v3.691`: with `0x10000` set it reads
/// `str_args[0..4]` and checks the `<S>` suffix, then hands off to the database loader). Not
/// modelled: the command's file effects are unconfirmed, so it stays an unsupported command
/// (reported, nothing changes); `audit_game_static` counts how many a corpus game carries.
pub const OPCODE_DB_TEMP_FILE_IO: u32 = 256;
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
/// Command 125: allow or forbid moving the hero by clicking (as in Game.exe; see
/// [`EventWorld::click_move`]).
pub const OPCODE_CLICK_MOVE: u32 = 125;

/// The key code command 125's simulated key press takes for Enter
/// (`DIK_RETURN` 28 plus 100).
const KEY_CODE_ENTER: i32 = 128;
/// Command 241: change the tileset of the map shown to the one `int_args[0]` names (as in
/// Game.exe).
pub const OPCODE_CHANGE_TILESET: u32 = 241;
/// Command 280: shake the screen (see `screen_shake_command`).
pub const OPCODE_SCREEN_SHAKE: u32 = 280;
/// Command 99: an editor checkpoint ("`Special` Checkpoint"). Game.exe does nothing for it and
/// moves on.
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
/// Command 173: erase a map event, at once or fading out (see `erase_command`).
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
/// Command 1000: the Pro Editor's system operations. Only
/// [`PRO_SYSTEM_RESTART`] does something here.
pub const OPCODE_PRO_SYSTEM: u32 = 1000;
/// Command 1000's sub-operation "restart the game with launch arguments".
pub const PRO_SYSTEM_RESTART: i32 = 6;
/// Command 1002: the Pro Editor's event skip marker. Inside a common event of the Main Event
/// interpreter it ends the interpreter's whole call stack; anywhere else it is a no-op.
pub const OPCODE_PRO_SKIP_MARKER: u32 = 1002;
/// Command 10001: a platform extension command found in some commercial games (a no-op here).
pub const OPCODE_PLATFORM_EXT: u32 = 10001;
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
mod opcodes_info;
mod opcodes_numeric;
mod opcodes_picture;
mod opcodes_string;
mod opcodes_world;
mod scope;
#[cfg(test)]
mod tests;

pub(crate) use opcodes_audio::SOUND_PLAY;
use opcodes_audio::*;
use opcodes_control::*;
use opcodes_database::*;
use opcodes_display::*;
use opcodes_info::*;
pub(crate) use opcodes_numeric::parse_leading_int;
use opcodes_numeric::*;
use opcodes_picture::*;
use opcodes_string::*;
use opcodes_world::*;
pub(crate) use scope::cell_address;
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

/// The save files command 220 read, kept only while a host asks for them ([`Self::wanted`]):
/// the slot may be written over later.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadCopy {
    /// Whether a load is to keep the files it reads.
    pub wanted: bool,
    /// The files of the latest load, named as the game folder names them; the host takes them.
    pub files: Option<Vec<(String, Vec<u8>)>>,
}

/// Lines of text the game has put to the player and no host has taken yet: the newest
/// [`SAID_LIMIT`].
const SAID_LIMIT: usize = 64;

/// Something the player was told, or told the game, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// A message (command 101), its value codes filled in and its formatting removed.
    Message(String),
    /// The option picked in a choice window.
    Choice(String),
}

/// The [`Said`] lines waiting for a host. They tell what happened, not how the game is: they
/// are no part of a savestate and do not count when two games are compared.
#[derive(Debug, Clone, Default)]
pub struct SaidLines(Vec<Said>);

impl PartialEq for SaidLines {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for SaidLines {}

impl SaidLines {
    /// Adds `said`; the oldest goes when nothing takes them.
    pub(crate) fn push(&mut self, said: Said) {
        if self.0.len() >= SAID_LIMIT {
            self.0.remove(0);
        }
        self.0.push(said);
    }

    /// Takes the lines, the oldest first.
    pub fn take(&mut self) -> Vec<Said> {
        std::mem::take(&mut self.0)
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
    /// The databases as the game's files hold them, which a return to the title and a load
    /// start from again. `None` leaves [`Self::databases`] as the commands left them.
    pub databases_at_boot: Option<Rc<Databases>>,
    /// A copy of the save files a load read, for a host that asks for one.
    pub load_copy: LoadCopy,
    /// What the player was told since a host last took it.
    pub said: SaidLines,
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
    /// Whether the Main Event interpreter has a common event anywhere in its call stack,
    /// published by the [`crate::EventRunner`] so a parallel interpreter's Pro skip marker
    /// (1002) knows whether there is a call to unwind.
    pub main_event_in_common: bool,
    /// Set by a parallel interpreter's Pro skip marker (1002) while the Main Event runs a
    /// common event; the [`crate::EventRunner`] unwinds the Main Event at its next step, so a
    /// skip-recovery autorun common event starts at once.
    pub abort_main_event: bool,
    /// Moves command 130 gave party followers (targets `-3..=-7`), oldest first, applied by
    /// the [`crate::EventRunner`] with the events' moves.
    pub follower_transfers: Vec<FollowerTransferRequest>,
    /// Flashes and shakes command 290 gave characters, oldest first,
    /// applied by the [`crate::EventRunner`] before anything steps them.
    pub character_effects: Vec<CharacterEffectRequest>,
    /// Settings command 290 changed on characters (types 7..=16), oldest
    /// first, applied by the [`crate::EventRunner`] with the map at hand.
    pub character_changes: Vec<CharacterChangeRequest>,
    /// The screen mask (command 290 target 3): its writes, whether it is active, and the map's
    /// mask flag ([`crate::screen_mask`]).
    pub mask: crate::screen_mask::MaskState,
    /// The character mask flags command 290 target 3 types 7 / 8 set, oldest first, applied by
    /// the [`crate::EventRunner`] with the character effects.
    pub character_masks: Vec<crate::screen_mask::CharacterMaskRequest>,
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
    /// The message or choice window is some event's already: the game has one of each, so a
    /// command that would open one waits for it. Kept by [`crate::EventRunner`] during an update.
    pub window_taken: bool,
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
    /// Keyboard keys command 125 simulated with its `flags >> 28 == 1` form (any key code
    /// `100..=355`, `100 +` the `DirectInput` code). The next tick ORs them into the held
    /// keyboard, then clears them, so key waits (123), messages, choices, keyboard input and the
    /// hero's movement see them as a physical press ([`crate::event::EventRunner::tick`]).
    pub simulated_keys: KeyboardKeys,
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

/// The font slot and size a choice's text takes from a `\font[n]` or `\f[n]` code: from the
/// character `from` of the visible text (counted as [`ChoiceColor::from`] is) to the next code of
/// the same kind. The codes at one place are one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceStyle {
    /// Index of the first character of the visible text the run covers.
    pub from: usize,
    /// Sub-font `n` of `\font[n]`, when the run sets one.
    pub font: Option<i32>,
    /// Font size `n` of `\f[n]`, when the run sets one.
    pub size: Option<i32>,
}

/// `runs` of one choice row, opening in the font and size `held` from the rows before it where
/// the row's first character sets none of its own; `held` becomes what holds after the row.
fn carry_choice_style(
    held: &mut (Option<i32>, Option<i32>),
    mut runs: Vec<ChoiceStyle>,
) -> Vec<ChoiceStyle> {
    let (font, size) = *held;
    match runs.first_mut().filter(|run| run.from == 0) {
        Some(run) => {
            run.font = run.font.or(font);
            run.size = run.size.or(size);
        }
        None if font.is_some() || size.is_some() => runs.insert(
            0,
            ChoiceStyle {
                from: 0,
                font,
                size,
            },
        ),
        None => {}
    }
    for run in &runs {
        *held = (run.font.or(held.0), run.size.or(held.1));
    }
    runs
}

/// The `\font[n]` and `\f[n]` codes of `text`, in order, with where each takes effect among the
/// characters of [`ExpandedText::plain`].
fn choice_styles(text: &ExpandedText) -> Vec<ChoiceStyle> {
    let mut styles: Vec<ChoiceStyle> = Vec::new();
    let mut at: usize = 0;
    let mut set = |at: usize, font: Option<i32>, size: Option<i32>| match styles
        .last_mut()
        .filter(|run| run.from == at)
    {
        Some(run) => {
            run.font = font.or(run.font);
            run.size = size.or(run.size);
        }
        None => styles.push(ChoiceStyle {
            from: at,
            font,
            size,
        }),
    };
    for (index, line) in text.lines.iter().enumerate() {
        if index > 0 {
            at = at.saturating_add(1);
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => {
                    at = at.saturating_add(text.chars().count());
                }
                &TextSpan::Format(FormatCode::Font(slot)) => set(at, Some(slot), None),
                &TextSpan::Code(LayoutCode::FontSize(size)) => set(at, None, Some(size)),
                _ => {}
            }
        }
    }
    styles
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
    /// The `\font[n]` and `\f[n]` codes of each of [`Self::options`] ([`ChoiceStyle`]); none for a
    /// row in the primary font at the base size. A saved prompt does not keep them.
    pub styles: Vec<Vec<ChoiceStyle>>,
    /// Index into [`Self::options`].
    pub cursor: usize,
    /// What a cancel does for this prompt.
    pub cancel: ChoiceCancel,
    /// Case number of each shown option.
    cases: Vec<i32>,
    /// Index of the `102` command in the top frame.
    at: usize,
    /// Updates left, the one that opened it included, before the window reads keys or the
    /// mouse ([`CHOICE_OPENING_UPDATES`]). A saved prompt does not keep it.
    opening: u8,
}

/// The update that opens a choice window and the four after it: the window reads no input on
/// any of them.
const CHOICE_OPENING_UPDATES: u8 = 5;

/// The rows of a [`ChoicePrompt`] as a window draws them: the options, then their colors, images
/// and font codes.
pub type ChoiceRows<'a> = (
    &'a [String],
    &'a [Vec<ChoiceColor>],
    &'a [Vec<ChoiceImage>],
    &'a [Vec<ChoiceStyle>],
);

impl ChoicePrompt {
    /// The options with the codes a window draws them with.
    #[must_use]
    pub fn drawn(&self) -> ChoiceRows<'_> {
        (&self.options, &self.colors, &self.images, &self.styles)
    }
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
        /// The forced route a Game.exe save holds the hero on, which the host puts her back on.
        hero_route: Option<Box<crate::save::SavedRoute>>,
        /// The hero's exact half tile, which a Game.exe save holds (`None` for an engine
        /// save: the hero then stands on the tile `x`, `y`).
        hero_half_tile: Option<HalfPoint>,
        /// Where the followers stood (empty for an engine save, which puts them on the hero).
        followers: Vec<FollowerPlace>,
        /// The hero's height off the ground as the save holds it (`None` for an engine save),
        /// which the host gives the hero back.
        hero_height: Option<i32>,
        /// The pictures the save attaches to characters, which replace the ended game's.
        attachments: crate::picture::PictureAttachments,
        /// The characters the screen mask clips, by ID, as a Game.exe save flags them;
        /// the host gives them back once the map is loaded. `None` leaves the flags alone.
        masked_characters: Option<std::collections::BTreeSet<i32>>,
        /// The panorama number (system variable 66) the save itself holds, read before the
        /// running game's variables fill in what the save lacks. `None` for a save that holds
        /// none: the loaded map's own panorama then stands.
        panorama: Option<i32>,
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
    /// The game restarts as a new process given these launch arguments: a full boot, saves and
    /// settings kept.
    RestartGame {
        /// The arguments, value codes expanded.
        arguments: String,
    },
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
    /// The behavior anomalies counted since the host last took them.
    anomalies: AnomalyCounters,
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

    /// Stops the run as [`Self::purge`] does, but hands over its open window: a run that only
    /// holds the message or question, to be answered and never resumed. `None`, with the run
    /// left alone, when it has no window open.
    pub(crate) fn take_window(&mut self) -> Option<Self> {
        if !self.has_prompt() {
            return None;
        }
        let mut running = self.running.take()?;
        running.frames.clear();
        let window = Self {
            running: Some(running),
            sounds: std::mem::take(&mut self.sounds),
            parallel: true,
            ..Self::default()
        };
        self.purge();
        Some(window)
    }

    /// Returns whether a command list is being run.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Returns whether the run has a common event in its call stack (any frame).
    pub fn in_common_event(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|event| event.frames.iter().any(|f| f.common_event.is_some()))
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

    /// The prompt whose window is there to see: [`Self::choices`], except while the message
    /// above it is not all shown.
    pub(crate) fn shown_choices(&self) -> Option<&ChoicePrompt> {
        let event = self.running.as_ref()?;
        if event.message_holds_choice_window() {
            return None;
        }
        event.choice.as_ref()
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

    /// The behavior anomalies counted since the last call ([`BehaviorAnomaly`]), cleared.
    pub fn take_anomalies(&mut self) -> AnomalyCounters {
        std::mem::take(&mut self.anomalies)
    }

    /// The behavior anomalies counted since the last [`Self::take_anomalies`].
    pub fn anomalies(&self) -> &AnomalyCounters {
        &self.anomalies
    }

    /// Asks the message on screen to close without an answer (command 105,
    /// run by any event): its window closes it at its next update past the
    /// open delay ([`ShownMessage::update`]), never with a choice open. True if
    /// a message is shown.
    pub fn force_close_message(&mut self) -> bool {
        match self
            .running
            .as_mut()
            .and_then(|event| event.message.as_mut())
        {
            Some(message) => {
                message.request_close();
                true
            }
            None => false,
        }
    }

    /// The main event's message, while command 105's request waits for it.
    pub(crate) fn close_requested(&self) -> bool {
        self.shown_message()
            .is_some_and(ShownMessage::close_requested)
    }

    /// One update of the open choice window's opening: the runner calls this as each update
    /// begins, as must a host that drives an interpreter itself.
    pub fn advance_choice_window(&mut self) {
        if let Some(prompt) = self
            .running
            .as_mut()
            .and_then(|event| event.choice.as_mut())
        {
            prompt.opening = prompt.opening.saturating_sub(1);
        }
    }

    /// Whether the open choice's window is kept closed below its message, which also keeps its
    /// opening from starting.
    pub(crate) fn choice_window_held(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(RunningEvent::message_holds_choice_window)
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
    pub fn answer_prompt(&mut self, input: &ControlInput, world: &mut EventWorld) -> bool {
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
            // for it. Up to 2.x it looks before the message takes this press,
            // so the press that finishes the message is not also an answer.
            let held = event.message_holds_choice_window();
            if let Some(message) = &mut event.message {
                message.update_above_choices(pressed);
                self.sounds.extend(message.take_sounds());
            }
            if held {
                return false;
            }
            let mut picked = None;
            let answered = event.answer_choice(
                input,
                &ChoiceWindow::of(world),
                &mut self.sounds,
                &mut picked,
            );
            if let Some(picked) = picked {
                world.said.push(Said::Choice(picked));
            }
            return answered;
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
        self.run_frame(scope, Frame::new(commands, FrameSource::Synthetic));
    }

    /// [`Self::start_shared`] with page `page_index` of the map event `scope` names, the page
    /// `commands` were read from: a savestate names the frame by its page
    /// ([`FrameSource::MapEvent`]).
    pub fn start_map_page(
        &mut self,
        scope: EventScope,
        commands: Arc<CommandList>,
        page_index: usize,
    ) {
        let source = FrameSource::MapEvent {
            map_id: scope.map_id,
            event_id: scope.event_id,
            page_index,
        };
        self.run_frame(scope, Frame::new(commands, source));
    }

    /// Starts common event `event` as the root of a new run (an autorun or
    /// parallel trigger), replacing any running event. It keeps its common
    /// self variables as they are: no arguments are passed. `scope` names the
    /// map event whose self variables `1100000 + n` refer to.
    pub fn start_common(&mut self, scope: EventScope, event: &CommonEventDef) {
        let frame = Frame::new(
            Arc::clone(&event.commands),
            FrameSource::CommonEvent(event.id),
        );
        self.trace_page = 0;
        self.run_frame(scope, frame);
    }

    fn run_frame(&mut self, scope: EventScope, mut frame: Frame) {
        if frame.common_event.is_some() {
            frame.entry_map.get_or_insert(scope.map_id);
        }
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
    /// ([`RouteResume::RouteStarted`]): Game.exe runs the character's route before the command
    /// returns, so the commands that follow in the same tick must see what the route's first pass
    /// did, and the route must see the variables as they are at the 201. The caller starts
    /// [`EventWorld::move_routes`] (the [`crate::EventRunner`] does) and calls again, until the
    /// result is [`RouteResume::Done`]; the call that goes on reads the input the stopped call had
    /// left instead of its own.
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
}

/// Shows the hero's position, height and moving flag, as an event's writes to the character
/// variables set them, to the map info that character queries read: the queries after the write
/// in the same tick see it. Without a write waiting, the runner's own view stands.
///
/// A camera write (system variable 104 / 105) moves the camera the screen positions of
/// command 124 are measured from at once, too (a synchronous camera
/// refresh): the runner places the scroll at that position next frame, locked or not.
fn sync_hero_info(map_info: &mut MapInfo, vars: &VariableStore) {
    // Character queries read the drawn shadows: a shadow written this tick shows from the
    // next ([`VariableStore::latch_shadows`]), but a load mid-run latches at once.
    map_info.show_shadows(&vars.drawn_shadows);
    // A map event's shadow has no such delay: the next command reads what was written.
    for (event_id, shadow) in vars.pending_event_shadows() {
        map_info.show_event_shadow(event_id, shadow);
    }
    if vars.has_camera_writes() {
        map_info.camera = vars.camera;
    }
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
