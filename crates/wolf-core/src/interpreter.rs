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

use std::collections::HashSet;
use std::rc::Rc;

use regex::Regex;
use wolf_parsers::{EventCommand, WolfEncoding};

use crate::actor::{MoveRoute, ROUTE_WAIT, RouteTarget};
use crate::audio::{
    AudioRequest, BGM_LIST_TYPE, BgmChange, BgmTrack, SE_LIST_TYPE, SoundEffect, bgm_pitch_percent,
    bgm_volume_percent, list_entry, map_music, pan_factor, parse_audio_spec,
};
use crate::character_effect::{
    CharacterChange, CharacterChangeRequest, CharacterEffect, CharacterEffectRequest,
};
use crate::choice_hit::{ChoiceHitLayout, ChoiceHitSettings};
use crate::common_event::{CommonEventDef, CommonEvents, MAX_NUMBER_ARGS, MAX_STRING_ARGS};
use crate::database::{Databases, DbAddress, DbCell, DbKind};
use crate::direction::Direction;
use crate::input::{
    DirectionCodes, DirectionState, HeldFrames, InputSnapshot, MouseState, WaitCodes,
};
use crate::key_input::{self, BasicKeyRead, BasicKeyReads, KeyInput};
use crate::key_permissions::{KeyMask, KeyPermissions};
use crate::map_edit::{ChipOverwrite, literal_chip_slot, slot_tile};
use crate::map_info::{CharacterLookup, MapInfo};
use crate::message::{ShownMessage, Typewriter, display_lines_with, face_id};
use crate::parallel::NO_MAP_EVENT;
use crate::party::Party;
use crate::picture::{
    Anchor, BlendMode, Metrics, PictureAction, PictureChange, PictureCommand, PictureMetrics,
    PictureSource, Pictures, SAME, picture_info,
};
use crate::picture_effect::{PatternMode, PictureEffect};
use crate::random::{RandomSource, SeededRandom, SharedRandom};
use crate::save::{
    BgmLevels, DEFAULT_SAVE_PATH, MapTiles, NativeBase, SYSTEM_CURRENT_SAVE,
    SYSTEM_SAVE_READ_CHECK, SaveData, SavedEvent, Saves,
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
    SYSTEM_MESSAGE_SHOWING, SYSTEM_MESSAGE_SPEED, SYSTEM_MOUSE_X, SYSTEM_MOUSE_Y,
    SYSTEM_RUBY_FONT_SIZE, SYSTEM_SCREEN_HEIGHT, SYSTEM_SCREEN_WIDTH, SYSTEM_TILE_SIZE,
    is_read_only_system,
};
use crate::text_codes::{
    Align, ExpandedText, FormatCode, TextSpan, expand, expand_regex_values, expand_values,
};
use crate::transition::{ScreenTransition, TRANSITION_IMAGE_TYPE, Transition};
use crate::variables::{
    COMMON_SELF_STRINGS, CommonSelves, Comparison, DbRef, EventScope, SYSTEM_BGM_PITCH,
    SYSTEM_BGM_VOLUME, SYSTEM_STRING_MESSAGE_TEXT, VarRef, VariableStore,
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
/// Regex Replace and the two Regex Extract forms (all matches, one match).
/// Not modelled, but Game.exe charges them like a file operation.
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
/// [`apply_info_operation`]).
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
/// [`sound_command`]).
pub const OPCODE_SOUND: u32 = 140;
/// Command 150: show, move or erase pictures (see [`picture_command`]).
pub const OPCODE_PICTURE: u32 = 150;
/// Command 290: picture, character, map or mask effects (picture effects,
/// see [`effect_command`], character flash and shake, see
/// [`character_effect_command`], and the map's zoom, see
/// [`map_zoom_command`]).
pub const OPCODE_EFFECT: u32 = 290;
/// Command 126: enable or disable basic keys (see
/// [`KeyPermissions::apply`]).
pub const OPCODE_KEY_PERMISSIONS: u32 = 126;
/// Command 125: allow or forbid moving the hero by clicking (Game.exe
/// handler; see [`EventWorld::click_move`]).
pub const OPCODE_CLICK_MOVE: u32 = 125;
/// Command 241: change the tileset of the map shown to the one `int_args[0]`
/// names (Game.exe, handler).
pub const OPCODE_CHANGE_TILESET: u32 = 241;
/// Command 280: shake the screen (see [`screen_shake_command`]).
pub const OPCODE_SCREEN_SHAKE: u32 = 280;
/// Command 99: an editor checkpoint ("[Special] Checkpoint"). Game.exe's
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
/// see [`erase_command`]).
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
/// Command 240, which Game.exe's dispatcher passes over.
pub const OPCODE_DEPRECATED_240: u32 = 240;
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
pub const OPCODE_LOOP_END: u32 = 498;
/// Command 4: a comment of older tools, its text in `str_args[0]`.
pub const OPCODE_LEGACY_COMMENT: u32 = 4;
/// Command 104: close the open choice prompt and message at once.
pub const OPCODE_FORCE_CLOSE_CHOICE: u32 = 104;
/// Command 251: load a CSV file into a database type.
pub const OPCODE_DB_FILE_IO: u32 = 251;
/// Command 252: insert or delete rows of a database type.
pub const OPCODE_DB_DYNAMIC_ROW: u32 = 252;
/// Command 255: read a database cell into a variable (`[field, row, type,
/// flags, dest]`).
pub const OPCODE_DB_QUERY: u32 = 255;
/// Command 257: pick a database row by weight.
pub const OPCODE_DB_LOTTERY: u32 = 257;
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
    pub held: InputSnapshot,
    pub pressed: InputSnapshot,
    pub previous: InputSnapshot,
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
    /// to read.
    pub const fn without_presses(self) -> Self {
        Self {
            pressed: InputSnapshot::NONE,
            wait: WaitCodes::NONE,
            ..self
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
    pub variables: VariableStore,
    pub databases: Databases,
    pub common_events: CommonEvents,
    /// Every common event's self variables.
    pub common_selves: CommonSelves,
    pub pictures: Pictures,
    /// The map and its characters as command 124 reads them, taken by the
    /// [`crate::EventRunner`] before the events run.
    pub map_info: MapInfo,
    /// The `SysDataBase` BGM list row playing, set by the host (command 124
    /// "Playing BGM Number"); `None` reads as -1.
    pub playing_bgm: Option<i32>,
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
    /// applied by the [`crate::EventRunner`] (Game.exe sets at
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
    /// The tileset ID command 241 last asked for, which the host loads for
    /// the map shown and clears.
    pub tileset_request: Option<u32>,
    /// The Game.exe save the running game was loaded from (command 220),
    /// which a later save is written over; none for a game that was not
    /// loaded.
    pub loaded_save: NativeBase,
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
            frame_step: self.frame_step,
            ..Self::default()
        };
    }
}

/// A map event command 173 erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EraseRequest {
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
    pub event_id: u32,
    /// The destination of the event's body, in half tiles. Out of range
    /// values are the runner's to refuse.
    pub x: i32,
    pub y: i32,
}

/// System string 33, "[RO] Playing BGM File".
pub const SYSTEM_STRING_PLAYING_BGM: u32 = 33;
/// System string 68, "Current Keyboard Input Text": the text of the
/// keyboard input box (command 122 source 3) while the event waits on it,
/// copied each frame (the system string
/// switch reads it there, case 68).
pub const SYSTEM_STRING_KEYBOARD_INPUT: u32 = 68;

impl EventWorld {
    /// Records the music playing, as events read it: its BGM list row
    /// (`number`, command 124 "Playing BGM Number"; `None` when the music
    /// is not from the list) and its file (system string 33, "[RO] Playing
    /// BGM File"; the name as the list or map settings give it,
    /// provisional).
    pub fn set_playing_bgm(&mut self, number: Option<i32>, file: &str) {
        record_playing_bgm(&mut self.playing_bgm, &mut self.variables, number, file);
    }

    /// Starts map `map_id`'s music as Game.exe's map load does: records it as playing and sets system variables 95 / 96
    /// ([`record_bgm_levels`]), then 95 once more to the volume the map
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
    pub opcode: u32,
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
            n => Self::AsChoice(usize::try_from(n - FIRST_CHOICE_CASE).unwrap_or(0)),
        }
    }
}

/// A `\c[n]` in a choice's text: from the character `from` of the visible text (counted after
/// the codes and the `<C>` / `<R>` tag are dropped) to the end of the row or the next `\c`, the
/// text is drawn in row `row` of `SysDataBase` type 12 "Text Colors".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceColor {
    pub from: usize,
    pub row: i32,
}

/// The `\c[n]` codes of `text`, in order, with where each takes effect among the characters of
/// [`ExpandedText::plain`].
fn choice_colors(text: &ExpandedText) -> Vec<ChoiceColor> {
    let mut colors = Vec::new();
    let mut at = 0;
    for (index, line) in text.lines.iter().enumerate() {
        if index > 0 {
            at += 1;
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => {
                    at += text.chars().count();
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
    /// Index into [`Self::options`].
    pub cursor: usize,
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
        choices: Vec<String>,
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
        map_id: u32,
        x: i32,
        y: i32,
        direction: u8,
        events: Vec<SavedEvent>,
        tiles: Option<MapTiles>,
        /// The opacity the save's hero block holds (`None` for an engine save), which the host
        /// gives the hero back.
        hero_opacity: Option<u8>,
    },
    /// Command 130 on the hero. The host moves the hero, then calls
    /// [`EventInterpreter::resume`] again to continue the event. A map
    /// event's move is not a signal: see [`EventTransferRequest`].
    MapTransfer {
        /// Always [`TRANSFER_TARGET_HERO`].
        target: i32,
        map_id: u32,
        /// The destination in half tiles.
        x: i32,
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
    /// Runs a parallel page or common event (Game.exe's), where
    /// command 220 cannot load.
    parallel: bool,
    /// The frame stack of the run that ended last, emptied, so that a parallel event starting
    /// again every tick reuses its allocation. Always empty while it is idle, so it takes no
    /// part in comparisons.
    spare_frames: Vec<Frame>,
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
        input: ControlInput,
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
        let input = window.keys.map_or(input, |keys| keys.filter_control(input));
        let mouse = window
            .mouse
            .as_ref()
            .map(|rules| rules.frame(prompt.options.len(), &input));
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
    commands: Rc<Vec<EventCommand>>,
    /// Next command to run.
    pc: usize,
    /// Open loops, innermost last.
    loops: Vec<OpenLoop>,
    /// `(C[index], destination)`: the value handed to the caller on return.
    returns: Option<(usize, i32)>,
    /// The common event this frame runs, whose common self variables it
    /// uses; `None` for the map event.
    common_event: Option<u32>,
}

impl Frame {
    fn new(commands: Rc<Vec<EventCommand>>, common_event: Option<u32>) -> Self {
        Self {
            commands,
            pc: 0,
            loops: Vec::new(),
            returns: None,
            common_event,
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

/// Variable access for one frame: references resolve against the store,
/// the map event's self variables, the common self variables (the frame's
/// own, and any common event's by `15_000_000 + 100 * id + n`), and
/// the databases (`1e9` user, `1.1e9` variable, `1.3e9` system cells).
struct Scope<'a> {
    vars: &'a mut VariableStore,
    common_selves: &'a mut CommonSelves,
    /// The common event the frame runs (none for a map event): the owner
    /// of the `1_600_000 + n` references.
    current_common_event: Option<u32>,
    event: EventScope,
    dbs: &'a mut Databases,
}

/// The address of the database cell `cell` names.
fn cell_address(cell: DbRef) -> DbAddress<'static> {
    let index = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
    DbAddress {
        type_name: None,
        type_index: index(cell.type_index),
        data_name: None,
        data_index: index(cell.data_index),
        field_name: None,
        field_index: index(cell.field_index),
    }
}

impl Scope<'_> {
    /// The databases, for what reads them besides variable references.
    fn databases(&self) -> &Databases {
        self.dbs
    }

    /// The integer `raw` refers to. A database cell reads its number; a
    /// cell that is missing or holds a string reads 0.
    fn get_int(&self, raw: i32) -> i32 {
        let reference = VarRef::decode(raw);
        if let Some((kind, cell)) = reference.database() {
            return match self.dbs.get(kind, &cell_address(cell)) {
                Some(DbCell::Int(value)) => value,
                _ => 0,
            };
        }
        match reference {
            VarRef::CommonSelf(n) => self
                .current_common_event
                .map_or(0, |id| self.common_selves.int(id, n)),
            VarRef::OtherCommonSelf { common_event, slot } => {
                self.common_selves.int(common_event, slot)
            }
            _ => self.vars.get_int(self.event, raw),
        }
    }

    /// Stores `value` in the number `raw` refers to; false, changing
    /// nothing, when it is not one (a database cell that is missing or holds
    /// a string included).
    fn set_int(&mut self, raw: i32, value: i32) -> bool {
        let reference = VarRef::decode(raw);
        if log::log_enabled!(target: "wolf_var", log::Level::Debug) {
            log::debug!(target: "wolf_var", "{reference:?} = {} -> {value}", self.get_int(raw));
        }
        if let Some((kind, cell)) = reference.database() {
            return self.dbs.set(kind, &cell_address(cell), DbCell::Int(value));
        }
        match reference {
            VarRef::CommonSelf(n) => match self.current_common_event {
                Some(id) => self.common_selves.get_mut(id).set_int(n, value),
                None => false,
            },
            VarRef::OtherCommonSelf { .. } if reference.is_string_slot() => false,
            VarRef::OtherCommonSelf { common_event, slot } => self
                .common_selves
                .get_mut(common_event)
                .set_int(slot, value),
            _ => self.vars.set_int(self.event, raw, value),
        }
    }

    /// The string `raw` refers to: a string variable, a string slot of
    /// the common self variables, or a database string. A database cell
    /// that is missing reads as the empty string; one holding a number is
    /// no string (`None`).
    fn get_string(&self, raw: i32) -> Option<String> {
        let reference = VarRef::decode(raw);
        if let Some((kind, cell)) = reference.database() {
            return match self.dbs.get(kind, &cell_address(cell)) {
                Some(DbCell::Str(text)) => Some(text),
                Some(DbCell::Int(_)) => None,
                None => Some(String::new()),
            };
        }
        match reference {
            VarRef::String(n) => Some(self.vars.string(n).to_owned()),
            VarRef::SystemString(n) => Some(self.vars.system_string(n).to_owned()),
            VarRef::CommonSelf(n) if COMMON_SELF_STRINGS.contains(&n) => {
                let id = self.current_common_event?;
                Some(
                    self.common_selves
                        .get(id)
                        .map_or("", |c| c.string(n))
                        .to_owned(),
                )
            }
            // A set never written reads as the empty string.
            VarRef::OtherCommonSelf { common_event, slot }
                if COMMON_SELF_STRINGS.contains(&slot) =>
            {
                Some(
                    self.common_selves
                        .get(common_event)
                        .map_or("", |c| c.string(slot))
                        .to_owned(),
                )
            }
            _ => None,
        }
    }

    fn set_string(&mut self, raw: i32, value: &str) -> bool {
        let reference = VarRef::decode(raw);
        if let Some((kind, cell)) = reference.database() {
            return self
                .dbs
                .set(kind, &cell_address(cell), DbCell::Str(value.to_owned()));
        }
        match reference {
            VarRef::CommonSelf(n) => match self.current_common_event {
                Some(id) => self.common_selves.get_mut(id).set_string(n, value),
                None => false,
            },
            VarRef::OtherCommonSelf { .. } if !reference.is_string_slot() => false,
            VarRef::OtherCommonSelf { common_event, slot } => self
                .common_selves
                .get_mut(common_event)
                .set_string(slot, value),
            _ => self.vars.set_string(raw, value),
        }
    }

    /// `raw` as message text: its face line dropped and its text codes
    /// expanded ([`Self::value`]), a line's alignment kept.
    fn text_lines(&self, raw: &str) -> ExpandedText {
        display_lines_with(raw, |name, arg| self.value(name, arg))
    }

    /// [`Self::text_lines`] as the message window shows
    /// it.
    /// The window's typewriter takes system variable 9 as it opens,
    /// its rubies system variable 23.
    fn message(&self, raw: &str, encoding: WolfEncoding, frame_step: u32) -> ShownMessage {
        let typewriter = Typewriter {
            speed: self.vars.system_var(SYSTEM_MESSAGE_SPEED),
            encoding,
            frame_step,
        };
        let mut message = ShownMessage::new(raw, |name, arg| self.value(name, arg), typewriter);
        message.lines.ruby_size = self.ruby_size();
        message
    }

    /// `raw` with its text codes expanded, as lines (text pictures), its
    /// rubies taking system variable 23.
    fn expanded(&self, raw: &str) -> ExpandedText {
        ExpandedText {
            ruby_size: self.ruby_size(),
            ..expand(raw, |name, arg| self.value(name, arg))
        }
    }

    /// System variable 23 "Ruby Font Size", as its setter stores it
    /// (negatives as 0).
    fn ruby_size(&self) -> i32 {
        self.vars.system_var(SYSTEM_RUBY_FONT_SIZE).max(0)
    }

    /// The XY array codes `\xy[a:x:y]` (array number `a`) and
    /// `\xyN[name:x:y]`: the number at column `x`, row `y`, 0 where nothing
    /// is stored. Without the row, `[a:x]` and `[name:x]` give the whole
    /// column, a row to a line; with the array alone, `[a]` and `[name]`
    /// give the whole matrix ([`crate::xy_array::XyArray::dump`]). `None` for a malformed argument.
    fn xy_value(&self, named: bool, arg: &str) -> Option<String> {
        let number = |text: &str| text.trim().parse::<i32>().ok();
        let mut parts = arg.split(':');
        let array = parts.next()?;
        let x = match parts.next() {
            Some(text) => Some(number(text)?),
            None => None,
        };
        let row = match parts.next() {
            Some(text) => Some(number(text)?),
            None => None,
        };
        if parts.next().is_some() {
            return None;
        }
        let target = if named {
            XyTarget::Named(array.to_owned())
        } else {
            XyTarget::Numeric(u32::try_from(number(array)?).ok()?)
        };
        let array = self.dbs.xy_arrays.array(&target);
        Some(match (x, row) {
            (Some(x), Some(y)) => array.map_or(0, |array| array.get(x, y)).to_string(),
            (Some(x), None) => {
                let rows = array.map_or_else(Vec::new, |array| array.column(x));
                let rows: Vec<String> = rows.iter().map(ToString::to_string).collect();
                rows.join("\n")
            }
            (None, _) => array.map_or_else(String::new, |array| array.dump()),
        })
    }

    /// The value of text code `\name[arg]`: `v`, `s`, `sys`, `self`,
    /// `cself`, a database cell `udb` / `cdb` / `sdb` `[type:data:field]`, or
    /// an XY array cell (`xy`, `xyN`). `None` for other codes and malformed
    /// arguments.
    fn value(&self, name: &str, arg: &str) -> Option<String> {
        let number = |text: &str| text.trim().parse::<i32>().ok();
        if let Some(kind) = match name {
            "udb" => Some(DbKind::User),
            "cdb" => Some(DbKind::Variable),
            "sdb" => Some(DbKind::System),
            _ => None,
        } {
            let mut parts = arg.split(':').map(number);
            let (Some(Some(t)), Some(Some(d)), Some(Some(f)), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return None;
            };
            let address = DbAddress {
                type_name: None,
                type_index: t,
                data_name: None,
                data_index: d,
                field_name: None,
                field_index: f,
            };
            return Some(match self.dbs.get(kind, &address)? {
                DbCell::Int(value) => value.to_string(),
                DbCell::Str(text) => text,
            });
        }
        if matches!(name, "xy" | "xyN") {
            return self.xy_value(name == "xyN", arg);
        }
        let n = u32::try_from(number(arg)?).ok()?;
        let index = usize::try_from(n).ok()?;
        // `\v1[n]`..`\v9[n]` read spare variable slot `100_000 * digit + n`.
        if let Some(digit) = name
            .strip_prefix('v')
            .and_then(|d| d.parse::<u32>().ok())
            .filter(|_| name.len() == 2)
        {
            let slot = digit.checked_mul(100_000)?.checked_add(n)?;
            return Some(
                self.vars
                    .globals
                    .get(&slot)
                    .copied()
                    .unwrap_or(0)
                    .to_string(),
            );
        }
        match name {
            "v" => Some(self.vars.globals.get(&n).copied().unwrap_or(0).to_string()),
            "sys" => Some(self.vars.system_var(n).to_string()),
            "self" => Some(self.vars.self_var(self.event, index).to_string()),
            "s" => Some(self.vars.string(n).to_owned()),
            "cself" => {
                let cself = self
                    .current_common_event
                    .and_then(|id| self.common_selves.get(id));
                Some(if COMMON_SELF_STRINGS.contains(&index) {
                    cself.map_or("", |c| c.string(index)).to_owned()
                } else {
                    cself.map_or(0, |c| c.int(index)).to_string()
                })
            }
            _ => None,
        }
    }
}

impl EventInterpreter {
    pub fn new() -> Self {
        Self::default()
    }

    /// An interpreter for a parallel page or common event.
    pub fn parallel() -> Self {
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
    }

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
    /// 17..=19 ([`answer_choice`]); the message window reads every
    /// key.
    pub fn answer_prompt(&mut self, input: ControlInput, world: &EventWorld) -> bool {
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

    /// Starts `commands` for `scope`'s event (a copy is kept, so the map may
    /// change while it runs), replacing any running event. Nothing runs until
    /// [`Self::resume`].
    pub fn start(&mut self, scope: EventScope, commands: &[EventCommand]) {
        self.start_shared(scope, Rc::new(commands.to_vec()));
    }

    /// [`Self::start`] with a command list the caller already holds, which a page that starts
    /// again every tick shares instead of copying.
    pub fn start_shared(&mut self, scope: EventScope, commands: Rc<Vec<EventCommand>>) {
        self.run_frame(scope, Frame::new(commands, None));
    }

    /// Starts common event `event` as the root of a new run (an autorun or
    /// parallel trigger), replacing any running event. It keeps its common
    /// self variables as they are: no arguments are passed. `scope` names the
    /// map event whose self variables `1100000 + n` refer to.
    pub fn start_common(&mut self, scope: EventScope, event: &CommonEventDef) {
        let frame = Frame::new(Rc::clone(&event.commands), Some(event.id));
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

    /// Runs commands until one needs the host: a message or choice prompt
    /// (waiting for `input` on later calls), a wait, a key wait, a transfer,
    /// the end of the event, or [`MAX_COMMANDS_PER_RESUME`] commands. While
    /// waiting, calls whose input does not answer return `None`, as do calls
    /// when no event is running.
    ///
    /// A press that answers a message, choice or key wait is spent: commands
    /// run after it in the same call see it held, not pressed.
    pub fn resume(
        &mut self,
        input: ControlInput,
        world: &mut EventWorld,
    ) -> Option<InterpreterSignal> {
        let mut input = input;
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
            choice_hit,
            frame_step,
            close_message_request,
            screen_scroll,
            map_chip_overwrites,
            click_move,
            tileset_request,
            loaded_save,
            no_clip: _,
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
            if !event.answer_choice(input, &window, &mut self.sounds) {
                return None;
            }
            input = input.without_presses();
        } else if event.message.is_some() {
            if !input.confirm() {
                return None;
            }
            dismissed = event.message.take();
            input = input.without_presses();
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
                };
                scope.set_int(key.dest, code);
                event.key_wait = None;
                event.consumed_key = key_input::consumable(code).then_some(code);
            }
            return None;
        } else if let Some(wait) = &event.text_wait {
            // system string 68 mirrors the box each frame;
            // the input ends, then the event goes on this frame.
            variables
                .system_strings
                .insert(SYSTEM_STRING_KEYBOARD_INPUT, text_input.typed().to_owned());
            let answer = text_input.take_answer()?;
            let frame = event.frames.last_mut()?;
            let mut scope = Scope {
                vars: variables,
                common_selves,
                current_common_event: frame.common_event,
                event: event.scope,
                dbs: databases,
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
            let commands = Rc::clone(&frame.commands);
            let Some(command) = commands.get(frame.pc) else {
                return_from_frame(event, variables, common_selves, databases);
                continue;
            };
            let at = frame.pc;
            frame.pc += 1;
            let carried = dismissed.take();
            let location = (frame.common_event, event.scope, at);
            let mut scope = Scope {
                vars: variables,
                common_selves,
                current_common_event: frame.common_event,
                event: event.scope,
                dbs: databases,
            };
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
                    // System string 25 holds the text shown, for the game's
                    // own message window to copy.
                    scope
                        .vars
                        .set_system_string(SYSTEM_STRING_MESSAGE_TEXT, text.clone());
                    // a 101 whose next command is a 102 sets
                    // that one up at once: the message and the
                    // choice window are open together.
                    if let Some(next) = commands.get(at + 1)
                        && next.command_type == OPCODE_CHOICES
                        && let Some(prompt) = choice_prompt(next, at + 1, &mut scope)
                    {
                        frame.pc = at + 2;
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
                OPCODE_VARIABLE => apply_variable_operation(command, &mut scope, &mut random),
                OPCODE_STRING
                    if command.int_args.get(1).copied().unwrap_or(0) & 0x0F
                        == STRING_SOURCE_KEYBOARD =>
                {
                    match open_text_input(command, &mut scope) {
                        Some((wait, request)) => {
                            event.text_wait = Some(wait);
                            text_input.open(request);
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
                                event.consumed_key = key_input::consumable(code).then_some(code);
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
                        pictures,
                        metrics: metrics.get(),
                        screen: ScreenSpace::new(map_info, map_zoom),
                        mouse: input.held.mouse,
                    };
                    *mouse_polled |= reads_mouse_info(command);
                    apply_info_operation(command, &mut scope, &sources)
                }
                OPCODE_PICTURE => match picture_command(command, &scope) {
                    Some(picture) => {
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
                    *click_move = command.int_args.first().copied();
                    click_move.is_some()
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
                OPCODE_DATABASE => apply_database_operation(command, &mut scope),
                OPCODE_DB_QUERY => apply_database_query(command, &mut scope),
                OPCODE_DB_DYNAMIC_ROW => apply_dynamic_rows(command, &mut scope),
                OPCODE_DB_FILE_IO => apply_database_file_io(command, &mut scope, strings),
                OPCODE_DB_LOTTERY => apply_database_lottery(command, &mut scope, &mut random),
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
                OPCODE_PARTY => apply_party_command(command, &scope, party, character_changes),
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
                            screen_tone: Some(*screen_tone),
                            bank_capacities: databases.bank_capacities(),
                            hero_opacity: None,
                        };
                        saves.save(slot, &path, &data);
                        // Game.exe returns 1 on every path.
                        true
                    }
                    [SAVE_MODE_LOAD, _, ..] if self.parallel => {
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
                        };
                        let music = load_music(&data, databases);
                        let number = data.bgm_number;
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
                        );
                        let (number, file) = match &music {
                            BgmChange::Play { file, .. } => (number, file.clone()),
                            BgmChange::Stop { .. } => (None, String::new()),
                        };
                        record_playing_bgm(playing_bgm, variables, number, &file);
                        audio_requests.push(AudioRequest::Bgm(music));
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
                    // A wait that sets no count still ends the turn: a loop with a
                    // `Wait 0` runs once a frame instead of spinning through the
                    // frame (the counted waits end it on the next command's check).
                    if event.wait == 0 {
                        return None;
                    }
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
                    if let Some(commands) = page {
                        event.frames.push(Frame::new(commands, None));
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
                    map_chip_overwrites.extend(overwrite_command(command, &scope));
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
                    }
                    self.running = None;
                    return Some(InterpreterSignal::ReturnToTitle);
                }
                OPCODE_STOP_NON_PIC | OPCODE_RESUME_NON_PIC | OPCODE_DEPRECATED_240 => {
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
                OPCODE_JUMP_TO_LABEL => match find_label(command, &commands, &scope) {
                    Some(target) => {
                        jump_to_label(frame, at, target);
                        true
                    }
                    None => false,
                },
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
                        frame.pc = open.end + 1;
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
                        frame.pc = end + 1;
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
        }
        None
    }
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

/// The target of command 211 or 210, already resolved as a reference,
/// in the running interpreter whose top frame runs
/// `common_event`, with `count` common events:
/// - below 500,000: a map event ID (negative IDs name none);
/// - 500,000 up to 600,000: common event `target % 500000`;
/// - from 600,000: relative, `600100` being the running common event (-1
///   outside one): `current + target - 600100`, clamped to
///   `0..=count - 1` (negative first, then the last), then `% 500000`.
///
/// The common event is not checked against the list here: 211 checks none
/// at all (the runner starts it only if it exists), 210 shows an error and
/// calls nothing when it is not below `count`.
fn event_target(target: i32, common_event: Option<u32>, count: usize) -> EventTarget {
    if target < COMMON_EVENT_BASE {
        return u32::try_from(target).map_or(EventTarget::None, EventTarget::MapEvent);
    }
    let id = if target >= RELATIVE_COMMON_EVENT_BASE {
        let current = common_event
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(-1);
        let wanted = current
            .wrapping_add(target)
            .wrapping_sub(RELATIVE_COMMON_EVENT_SELF)
            .max(0);
        let last = i32::try_from(count).unwrap_or(i32::MAX).saturating_sub(1);
        wanted.min(last).wrapping_add(COMMON_EVENT_BASE)
    } else {
        target
    };
    u32::try_from(id % COMMON_EVENT_BASE).map_or(EventTarget::None, EventTarget::CommonEvent)
}

/// Records `command`, skipped at `location` (`(common event, map event,
/// index)`), unless that place was reported before.
fn report(
    unsupported: &mut Vec<UnsupportedCommand>,
    reported: &mut HashSet<(Option<u32>, Option<EventScope>, usize)>,
    command: &EventCommand,
    (common_event, scope, index): (Option<u32>, EventScope, usize),
) {
    // A common event's command is the same place whichever map event runs it.
    let key = (common_event, common_event.is_none().then_some(scope), index);
    if reported.insert(key) {
        log::warn!(
            "unsupported command {} {:?} (common event {:?}, event {}, index {}): skipped",
            command.command_type,
            command.int_args,
            common_event,
            scope.event_id,
            index
        );
        unsupported.push(UnsupportedCommand {
            opcode: command.command_type,
            int_args: command.int_args.clone(),
            scope,
            common_event,
            index,
        });
    }
}

/// Pops the top frame, handing a common event's return value to its
/// caller; the event completes when no frame is left.
fn return_from_frame(
    event: &mut RunningEvent,
    vars: &mut VariableStore,
    selves: &mut CommonSelves,
    dbs: &mut Databases,
) {
    let Some(finished) = event.frames.pop() else {
        return;
    };
    let (Some((index, destination)), Some(callee)) = (finished.returns, finished.common_event)
    else {
        return;
    };
    let Some(caller) = event.frames.last_mut() else {
        return;
    };
    // Read before the caller's variables are borrowed: a recursive call
    // shares them.
    let cself = selves.get_mut(callee);
    let value = if COMMON_SELF_STRINGS.contains(&index) {
        DbCell::Str(cself.string(index).to_owned())
    } else {
        DbCell::Int(cself.int(index))
    };
    let mut scope = Scope {
        vars,
        common_selves: selves,
        current_common_event: caller.common_event,
        event: event.scope,
        dbs,
    };
    match value {
        DbCell::Str(text) => scope.set_string(destination, &text),
        DbCell::Int(number) => scope.set_int(destination, number),
    };
}

/// A 210 / 300 call about to enter its callee: the arguments, resolved in
/// the caller's scope, wait to be written into the callee's common self
/// variables.
struct Call {
    frame: Frame,
    /// `C[0..5]`: the numbers passed, else the callee's defaults.
    numbers: [i32; MAX_NUMBER_ARGS],
    /// `C[5..5 + s]`: the strings passed.
    strings: Vec<String>,
}

impl Call {
    /// Writes the arguments into the callee's common self variables (its
    /// other variables keep their values) and returns its frame.
    fn enter(self, selves: &mut CommonSelves) -> Frame {
        if let Some(id) = self.frame.common_event {
            let cself = selves.get_mut(id);
            for (slot, &value) in self.numbers.iter().enumerate() {
                cself.set_int(slot, value);
            }
            for (j, text) in self.strings.iter().enumerate() {
                cself.set_string(COMMON_SELF_STRINGS.start + j, text);
            }
        }
        self.frame
    }
}

/// The frame for a 210 or 300 call from a frame running `common_event`, or
/// `None` when the callee is unknown.
///
/// 210 names the callee by `int_args[0]`, resolved as a reference and then
/// as [`event_target`] (Sample Game CE 127 line 136 calls `[C24, 0]` after
/// adding 500,000 to `C[24]`; CE 75 calls itself with `600100`). Calls to
/// map events (below 500,000) are [`map_event_call`]'s. `int_args[1]` packs the call: bits 0..4 the numeric argument count `n`,
/// bits 4..8 the string argument count `s`, bit `12 + j` string argument `j`
/// given literally (in `str_args`, after the callee name for 300) rather
/// than as a reference, and bit 24 a return destination. `int_args[2..]`
/// then holds `n` numbers, `s` string references (placeholders when
/// literal) and the destination. Checked against the declared argument
/// counts of every callee in the Sample Game. Numbers resolve in the
/// caller's scope, as do the value codes of literal strings; arguments left
/// out take the callee's defaults.
/// Command 242's arguments: layer, x, y, width, height, chip.
const OVERWRITE_ARGS: usize = 6;

/// Command 242: the rectangle to overwrite, or
/// `None` when the layer is not 1..=3 or the rectangle is empty,
/// where Game.exe passes the command over.
///
/// A chip given as a number (below 1,000,000) is an editor chip number,
/// converted to a slot by [`literal_chip_slot`]; one given as
/// a variable is the slot itself.
fn overwrite_command(command: &EventCommand, scope: &Scope<'_>) -> Option<ChipOverwrite> {
    let &[layer, x, y, width, height, chip, ..] = command.int_args.as_slice() else {
        return None;
    };
    let layer = usize::try_from(scope.get_int(layer).checked_sub(1)?)
        .ok()
        .filter(|&layer| layer < OVERWRITE_LAYERS)?;
    let (width, height) = (scope.get_int(width), scope.get_int(height));
    if width <= 0 || height <= 0 {
        return None;
    }
    let slot = if chip < LITERAL_LIMIT {
        literal_chip_slot(chip)
    } else {
        scope.get_int(chip)
    };
    Some(ChipOverwrite {
        layer,
        x: scope.get_int(x),
        y: scope.get_int(y),
        width,
        height,
        tile: slot_tile(slot)?,
    })
}

/// The layers of a map.
const OVERWRITE_LAYERS: usize = 3;
/// References start here; below is a literal.
const LITERAL_LIMIT: i32 = 1_000_000;

/// Command 281: `[header, x, y]`. Header bits 0..4
/// pick the operation (0 scroll by `(x, y)`, 1 back to the hero, 2 lock, 3
/// unlock), bits 4..8 the speed (8 is instant), bit 8 "(Wait)", bit 9 pixels
/// instead of tiles. `Some(true)` if the event should wait for the scroll,
/// `None` for the operations not decoded.
fn scroll_screen(
    command: &EventCommand,
    scope: &Scope<'_>,
    scroll: &mut ScreenScroll,
) -> Option<bool> {
    let &[header, x, y, ..] = command.int_args.as_slice() else {
        return None;
    };
    let speed = (header >> 4) & 0x0F;
    let wait = header & SCROLL_WAIT_FLAG != 0;
    match header & 0x0F {
        0 => {
            let (x, y) = (scope.get_int(x), scope.get_int(y));
            let unit = if header & SCROLL_PIXELS_FLAG != 0 {
                1
            } else {
                match scope.vars.system_var(SYSTEM_TILE_SIZE) {
                    size if size > 0 => size,
                    _ => DEFAULT_TILE_SIZE,
                }
            };
            scroll.scroll_by(x.wrapping_mul(unit), y.wrapping_mul(unit), speed);
        }
        1 => scroll.return_to_hero(speed),
        2 => scroll.lock(),
        3 => scroll.unlock(),
        _ => return None,
    }
    Some(wait && scroll.is_moving())
}

/// Command 281 header bit 8: wait for the scroll to end.
const SCROLL_WAIT_FLAG: i32 = 0x100;
/// Command 281 header bit 9: the amounts are pixels, not tiles.
const SCROLL_PIXELS_FLAG: i32 = 0x200;
/// The tile size of a game whose system variable 118 was never set.
const DEFAULT_TILE_SIZE: i32 = 16;

/// The name command 300 calls, its value codes expanded in the caller's
/// scope: "Room\\v[1]" calls "Room2" when V[1] is 2.
fn called_name(command: &EventCommand, caller: &Scope<'_>) -> Option<String> {
    let raw = command.str_args.first()?.as_str();
    Some(expand_values(raw, |name, arg| caller.value(name, arg)))
}

/// Whether command 300's expanded name matches a common event.
fn named_event_exists(command: &EventCommand, caller: &Scope<'_>, events: &CommonEvents) -> bool {
    called_name(command, caller).is_some_and(|name| events.by_name(&name).is_some())
}

/// Command 210's call of a map event: the target is `int_args[0]` resolved as
/// a reference, below 500,000 a map event ID of the map shown (`-1` the
/// running event), and `int_args[2]` the page, 0 when left out (provisional:
/// the page is not confirmed beyond Game.exe's reading it there).
///
/// `None` when the target is not a map event (a common event, or an ID
/// below -1, which are [`call_frame`]'s). `Some(None)` when the event, or
/// its page, is not on the map: Game.exe's routine leaves with status 1,
/// so the command is understood and does nothing. `Some(Some(commands))`
/// when there is a page to run.
fn map_event_call(
    command: &EventCommand,
    caller: &Scope<'_>,
    map: &MapInfo,
    this_event: Option<u32>,
) -> Option<Option<Rc<Vec<EventCommand>>>> {
    let args = &command.int_args;
    let target = caller.get_int(*args.first()?);
    if target >= COMMON_EVENT_BASE {
        return None;
    }
    let id = match target {
        -1 => this_event,
        _ => Some(u32::try_from(target).ok()?),
    };
    let page = args.get(2).map_or(0, |&raw| caller.get_int(raw));
    let commands = id
        .and_then(|id| map.pages.event(id))
        .zip(usize::try_from(page).ok())
        .and_then(|(record, page)| record.pages.get(page))
        .map(|page| Rc::new(page.commands.to_vec()))
        .filter(|commands| !commands.is_empty());
    Some(commands)
}

fn call_frame(
    command: &EventCommand,
    caller: &Scope<'_>,
    common_event: Option<u32>,
    events: &CommonEvents,
) -> Option<Call> {
    let args = &command.int_args;
    let callee = if command.command_type == OPCODE_CALL {
        let target = caller.get_int(*args.first()?);
        let EventTarget::CommonEvent(id) = event_target(target, common_event, events.len()) else {
            return None;
        };
        events.get(id)?
    } else {
        events.by_name(&called_name(command, caller)?)?
    };
    let header = args.get(1).copied().unwrap_or(0);
    let numbers = usize::try_from(header & 0x0F).unwrap_or(0);
    let strings = usize::try_from((header >> 4) & 0x0F).unwrap_or(0);
    let values = args.get(2..).unwrap_or(&[]);
    // `Game.exe` reads literal `j` as `str_args.at(j + 1)` in both 210
    // and 300: slot 0 is the called event's
    // name, empty in 210. Hand-built commands without that slot
    // start at 0.
    let literal_offset = usize::from(command.str_args.len() > strings);

    let mut number_args = callee.default_numbers;
    for (slot, value) in number_args.iter_mut().enumerate().take(numbers) {
        if let Some(&raw) = values.get(slot) {
            *value = caller.get_int(raw);
        }
    }
    let mut string_args = Vec::new();
    for j in 0..strings.min(MAX_STRING_ARGS) {
        let literal = header & (1 << (12 + j)) != 0;
        let text = if literal {
            // Game.exe runs a literal through the value-code expander
            // in the caller's scope, so "\\cself[9]?" reaches the
            // callee as "Skills?". Formatting codes stay for the
            // callee to show.
            command
                .str_args
                .get(literal_offset + j)
                .map(|s| expand_values(s.as_str(), |name, arg| caller.value(name, arg)))
        } else {
            values
                .get(numbers + j)
                .and_then(|&raw| caller.get_string(raw))
        };
        string_args.push(text.unwrap_or_default());
    }
    let destination = (header & CALL_RETURN_FLAG != 0)
        .then(|| values.get(numbers + strings).copied())
        .flatten();
    let mut frame = Frame::new(Rc::clone(&callee.commands), Some(callee.id));
    frame.returns = callee.return_index.zip(destination);
    Some(Call {
        frame,
        numbers: number_args,
        strings: string_args,
    })
}

/// The index just past the `212` label that the `213` `jump` names, in the
/// same command list; `None` when there is none. Both names are expanded:
/// "Return Point \cself[40]" jumps to "Return Point 1" when `C[40]` is 1.
/// Each of the Sample Game's 134 jumps names exactly one label of its own
/// event. Not emulated: the editor's caution that a jump into a branch of a
/// condition with an else case runs the else case after it.
fn find_label(jump: &EventCommand, commands: &[EventCommand], scope: &Scope<'_>) -> Option<usize> {
    let name = |command: &EventCommand| {
        let raw = command.str_args.first().map_or("", |s| s.as_str());
        scope.expanded(raw).plain()
    };
    let wanted = name(jump);
    commands
        .iter()
        .position(|c| c.command_type == OPCODE_LABEL && name(c) == wanted)
        .map(|index| index + 1)
}

/// A 213 at `at` jumping to `target` (the command after its label), as
/// Game.exe does: the loop stack pops one loop for each loop
/// around the jump but not the label (innermost first), then pushes each
/// loop around the label but not the jump (outermost first). Game.exe
/// matches loops by their place in the list, not by what ran: a loop
/// entered this way starts afresh, forever for a 170 (count 2,000,000,000)
/// and on its last pass for a 179 (count 0, ended by its `498`), whatever
/// count it had when a jump left it.
fn jump_to_label(frame: &mut Frame, at: usize, target: usize) {
    let label = target - 1;
    let commands = &frame.commands;
    let around = |opener: usize, end: usize, at: usize| opener < at && at < end;
    let static_loops: Vec<OpenLoop> = commands
        .iter()
        .enumerate()
        .take(at.max(label))
        .filter_map(|(opener, command)| {
            let remaining = match command.command_type {
                OPCODE_LOOP => None,
                OPCODE_LOOP_COUNT => Some(1),
                _ => return None,
            };
            let end = loop_end(commands, opener)?;
            (around(opener, end, at) != around(opener, end, label)).then_some(OpenLoop {
                opener,
                end,
                remaining,
            })
        })
        .collect();
    for open in static_loops.iter().rev() {
        if around(open.opener, open.end, at) {
            frame.loops.pop();
        }
    }
    frame.loops.extend(
        static_loops
            .into_iter()
            .filter(|open| around(open.opener, open.end, label)),
    );
    frame.pc = target;
}

/// Opens the loop at `at`: forever (170, `count` `None`) or `count` times
/// (179). Skipped when its end is missing or the count is not positive.
fn open_loop(frame: &mut Frame, at: usize, count: Option<i32>) {
    let Some(end) = loop_end(&frame.commands, at) else {
        frame.pc = skip_block(&frame.commands, at);
        return;
    };
    if count.is_some_and(|count| count <= 0) {
        frame.pc = end + 1;
        return;
    }
    let remaining = count;
    frame.loops.push(OpenLoop {
        opener: at,
        end,
        remaining,
    });
}

/// At the `498` at `at`: back to the start of its loop for another pass,
/// else on past it.
fn close_loop(frame: &mut Frame, at: usize) {
    // Loops left by a jump are closed with the first end reached outside them.
    while frame.loops.last().is_some_and(|open| open.end < at) {
        frame.loops.pop();
    }
    let Some(open) = frame.loops.last_mut() else {
        return;
    };
    if open.end != at {
        return;
    }
    match &mut open.remaining {
        Some(remaining) if *remaining <= 1 => {
            frame.loops.pop();
        }
        Some(remaining) => {
            *remaining -= 1;
            frame.pc = open.opener + 1;
        }
        None => frame.pc = open.opener + 1,
    }
}

/// Index of the `498` closing the loop opened at `opener`: the first
/// command after it back at the opener's depth.
fn loop_end(commands: &[EventCommand], opener: usize) -> Option<usize> {
    let depth = commands.get(opener)?.branch_depth;
    let (index, command) = commands
        .iter()
        .enumerate()
        .skip(opener + 1)
        .find(|(_, c)| c.branch_depth <= depth)?;
    (command.branch_depth == depth && command.command_type == OPCODE_LOOP_END).then_some(index)
}

/// The first command after the block opened at `opener` (its body is deeper).
fn skip_block(commands: &[EventCommand], opener: usize) -> usize {
    let depth = commands.get(opener).map_or(0, |c| c.branch_depth);
    commands
        .iter()
        .enumerate()
        .skip(opener + 1)
        .find(|(_, c)| c.branch_depth <= depth)
        .map_or(commands.len(), |(index, _)| index)
}

/// The prompt for command 102: `int_args[0]` holds the choice count (low
/// nibble) and the cancel rule (high nibble); `str_args` the choice texts.
/// Choices whose text is empty once substituted are hidden ("If the string is
/// blank, it won't be displayed in the choices", Sample Game "Cook"); `None`
/// when none is left. A choice keeps the alignment of its first line as a
/// `<C>` or `<R>` tag (left is the default): the window places the row
/// by it.
///
/// The cursor opens where system variable 7 "Initial Choice" says, which the
/// window takes and resets to 0 every time it opens: a
/// number past the last choice sits on the last one, a negative one on the
/// first, and a hidden choice is passed over for the next shown one, wrapping.
fn choice_prompt(command: &EventCommand, at: usize, scope: &mut Scope<'_>) -> Option<ChoicePrompt> {
    let header = command.int_args.first().copied().unwrap_or(0);
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    let initial = scope.vars.system_var(SYSTEM_INITIAL_CHOICE);
    scope.vars.system.insert(SYSTEM_INITIAL_CHOICE, 0);
    let (mut options, mut colors, mut cases) = (Vec::new(), Vec::new(), Vec::new());
    // Per choice as written, shown or hidden.
    let mut shown = Vec::new();
    for (case, raw) in (FIRST_CHOICE_CASE..).zip(command.str_args.iter().take(count)) {
        let expanded = scope.text_lines(raw.as_str());
        let text = expanded.plain();
        shown.push(!text.is_empty());
        if !text.is_empty() {
            options.push(match expanded.lines.first().map(|line| line.align) {
                Some(Align::Center) => format!("<C>{text}"),
                Some(Align::Right) => format!("<R>{text}"),
                _ => text,
            });
            colors.push(choice_colors(&expanded));
            cases.push(case);
        }
    }
    let mut cursor = usize::try_from(initial)
        .unwrap_or(0)
        .min(shown.len().saturating_sub(1));
    if let Some(enabled) = (0..shown.len())
        .map(|step| (cursor + step) % shown.len())
        .find(|&index| shown[index])
    {
        cursor = enabled;
    }
    // The shown choices before it.
    let cursor = shown[..cursor].iter().filter(|&&shown| shown).count();
    (!options.is_empty()).then_some(ChoicePrompt {
        options,
        colors,
        cursor,
        cancel: ChoiceCancel::from_code((header >> 4) & 0x0F),
        cases,
        at,
    })
}

/// The choice window's frame, each step
/// in turn:
///
/// 1. up or down, as the 4-dir code with key repeat reads it
///    ([`WaitCodes::four`] = 8 / 2), moves the cursor,
///    wrapping (the empty choices are not options: Game.exe skips them),
///    and plays system variable 18's sound, even
///    when the cursor stays on a single choice;
/// 2. confirm pressed picks the cursor's branch and plays
///    17's;
/// 3. cancel pressed, when the prompt has a cancel,
///    picks the cancel's branch over a confirm of the
///    same frame and plays 19's;
/// 4. with the mouse on ([`MouseFrame`]): the row under it becomes the
///    cursor row, silently; a left click picks the cursor's branch and
///    plays 17's; a right click, when the prompt has a cancel, picks it and
///    plays 19's.
///
/// `sounds` gets the system variables of the sounds played, in order.
/// The window's opening fade, which holds the keys until it ends,
/// is not modelled.
fn answer_choice(
    prompt: &mut ChoicePrompt,
    input: ControlInput,
    mouse: Option<MouseFrame>,
    sounds: &mut Vec<u32>,
) -> Option<CaseTarget> {
    let count = prompt.options.len().max(1);
    let moved = match input.wait.four {
        Some(Direction::Up) => Some((prompt.cursor + count - 1) % count),
        Some(Direction::Down) => Some((prompt.cursor + 1) % count),
        _ => None,
    };
    if let Some(cursor) = moved {
        prompt.cursor = cursor;
        sounds.push(SYSTEM_CHOICE_CURSOR_SE);
    }
    let mut target = None;
    if input.pressed.action
        && let Some(&case) = prompt.cases.get(prompt.cursor)
    {
        target = Some(CaseTarget::Case(case));
        sounds.push(SYSTEM_CHOICE_CONFIRM_SE);
    }
    let cancel = match prompt.cancel {
        ChoiceCancel::Branch => Some(CaseTarget::Cancel),
        ChoiceCancel::AsChoice(index) => Some(CaseTarget::Case(
            FIRST_CHOICE_CASE + i32::try_from(index).unwrap_or(0),
        )),
        ChoiceCancel::Disabled => None,
    };
    if input.pressed.cancel
        && let Some(cancel) = cancel
    {
        target = Some(cancel);
        sounds.push(SYSTEM_CHOICE_CANCEL_SE);
    }
    if let Some(mouse) = mouse {
        if let Some(row) = mouse.hover {
            prompt.cursor = row;
        }
        if mouse.left
            && let Some(&case) = prompt.cases.get(prompt.cursor)
        {
            target = Some(CaseTarget::Case(case));
            sounds.push(SYSTEM_CHOICE_CONFIRM_SE);
        }
        if mouse.right
            && let Some(cancel) = cancel
        {
            target = Some(cancel);
            sounds.push(SYSTEM_CHOICE_CANCEL_SE);
        }
    }
    target
}

/// Command 111: `int_args[0]` holds the condition count (low nibble) and the
/// else flag (`0x10`); then `(left, right, operator)` per condition, both
/// sides resolved as references. The first condition that holds picks case
/// `n` (1-based); with none, the else case. The flag is not required: the
/// Woditor 3.733 sample's common event 40 has `420` else markers under
/// headers without it, and its comments describe them running. A branch with
/// no `420` marker continues past its `499` either way ([`jump_to_case`]).
fn evaluate_condition(command: &EventCommand, scope: &Scope<'_>) -> Option<CaseTarget> {
    let args = &command.int_args;
    let header = args.first().copied()?;
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    for (n, &[left, right, op]) in (1..).zip(args[1..].as_chunks::<3>().0.iter().take(count)) {
        let (left, right) = (scope.get_int(left), scope.get_int(right));
        if Comparison::from_code(op).is_some_and(|op| op.holds(left, right)) {
            return Some(CaseTarget::Case(n));
        }
    }
    Some(CaseTarget::Else)
}

/// Command 112, confirmed in Game.exe: `int_args[0]`
/// holds the condition count (low nibble) and the else flag (`0x10`), as in
/// 111; then one descriptor per condition `i`:
///
/// - bits 0..24: the string tested, a variable reference (`C[9]` is
///   `1600009`);
/// - bits 24..28: `0` compares it with the literal `str_args[i]`, any other
///   value with the string `int_args[count + 1 + i]` refers to;
/// - bits 28..32: the operator ([`string_holds`]).
///
/// The right side's value codes are expanded first (as 122
/// does), whether literal or read from a variable; for operator 6 only
/// those inside `<<..>>` ([`expand_regex_values`]). The left
/// side is used as it is. The first condition that holds picks case
/// `i + 1`; with none, the else case if flagged.
///
/// `None` (skipped) when a side does not name a string (how Game.exe reads
/// a number as a string is not confirmed) or for an operator above 6.
fn evaluate_string_condition(
    command: &EventCommand,
    scope: &Scope<'_>,
) -> Option<Option<CaseTarget>> {
    let args = &command.int_args;
    let header = args.first().copied()?;
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    for i in 0..count {
        let descriptor = *args.get(1 + i)?;
        let left = scope.get_string(descriptor & 0x00FF_FFFF)?;
        let right = if (descriptor >> 24) & 0x0F == 0 {
            command
                .str_args
                .get(i)
                .map_or("", |s| s.as_str())
                .to_owned()
        } else {
            scope.get_string(*args.get(1 + count + i)?)?
        };
        let op = (descriptor >> 28) & 0x0F;
        let value = |name: &str, arg: &str| scope.value(name, arg);
        let holds = if op == STRING_REGEX_MATCH {
            regex_matches(&left, &expand_regex_values(&right, value))
        } else {
            string_holds(op, &left, &expand_values(&right, value))?
        };
        let case = i32::try_from(i + 1).ok()?;
        if holds {
            return Some(Some(CaseTarget::Case(case)));
        }
    }
    Some((header & CONDITION_ELSE_FLAG != 0).then_some(CaseTarget::Else))
}

/// String operator `op` of command 112 (jump table): `0`
/// equal, `1` not equal, `2` `left` contains `right`, `3` starts with it, `4`
/// does not contain it, `5` ends with it. Game.exe compares bytes (`find`
/// on the Shift-JIS strings); this compares the decoded text. `None` for 6
/// ([`regex_matches`]) and above.
fn string_holds(op: i32, left: &str, right: &str) -> Option<bool> {
    Some(match op {
        0 => left == right,
        1 => left != right,
        2 => left.contains(right),
        3 => left.starts_with(right),
        4 => !left.contains(right),
        5 => left.ends_with(right),
        _ => return None,
    })
}

/// Operator 6 of command 112: the regular expression match.
const STRING_REGEX_MATCH: i32 = 6;

/// Command 112's operator 6: whether all of `text` matches
/// `pattern`. Game.exe widens both strings, builds a
/// `std::wregex` from the pattern with the default (ECMAScript) syntax
/// and calls `std::regex_match`
/// (`_Matcher::_Match` with `_Full` set), so a pattern found inside the text
/// is not enough: `"W.*"` holds for `"Wolf"`, `"ol"` does not.
///
/// An invalid pattern throws `std::regex_error`; the handler's catch block
/// shows the error text and goes on with the next condition,
/// this one not holding. Patterns are read by the `regex` crate, which
/// rejects what it lacks (backreferences, lookaround): those conditions do
/// not hold either. Classes such as `\d` and `\w` follow Unicode here; what
/// `regex_traits<wchar_t>` puts in them is not confirmed.
fn regex_matches(text: &str, pattern: &str) -> bool {
    // Checked alone first: wrapping an unbalanced pattern (`a)|(b`) could
    // make it valid.
    if Regex::new(pattern).is_err() {
        return false;
    }
    Regex::new(&format!(r"\A(?:{pattern})\z")).is_ok_and(|whole| whole.is_match(text))
}

/// Where a branch opened at `opener` continues for `target`: just past the
/// matching case marker, else past the branch's `499` end.
fn jump_to_case(commands: &[EventCommand], opener: usize, target: Option<CaseTarget>) -> usize {
    let depth = commands.get(opener).map_or(0, |c| c.branch_depth);
    for (index, command) in commands.iter().enumerate().skip(opener + 1) {
        if command.branch_depth < depth {
            return index;
        }
        if command.branch_depth > depth {
            continue;
        }
        let matches = match (command.command_type, target) {
            (OPCODE_CASE, Some(CaseTarget::Case(n))) => command.int_args.first() == Some(&n),
            (OPCODE_ELSE, Some(CaseTarget::Else)) | (OPCODE_CANCEL, Some(CaseTarget::Cancel)) => {
                true
            }
            (OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL, _) => false,
            (OPCODE_BRANCH_END, _) => return index + 1,
            // Not a marker at the branch's depth: malformed, resume here.
            _ => return index,
        };
        if matches {
            return index + 1;
        }
    }
    commands.len()
}

/// The π Game.exe's angle functions use (a stored double, less
/// precise than [`std::f64::consts::PI`]).
// The shorter value is the point: it changes truncated results.
#[allow(clippy::approx_constant)]
const ANGLE_PI: f64 = 3.141_592_653_5;

/// The angle of the point `(x, y)` in tenths of a degree, `0..3600`, 0 for
/// the origin: `(3600 - t) % 3600` for `t = atan2(y, x) / -π * 1800`.
fn angle_of(x: i32, y: i32) -> i32 {
    (3600 - truncate(f64::from(y).atan2(f64::from(x)) / -ANGLE_PI * 1800.0)).rem_euclid(3600)
}

/// The angle functions of assignment codes 9..12 (Game.exe, jump
/// tables), on the destination `current` and the
/// operand `value`; `None` for other codes. Angles are in tenths of a
/// degree, and every result is truncated toward 0 (`cvttsd2si`), so
/// `sin 300` is 499 for the 0.49999999998 the game's π gives:
///
/// - `9` the angle of the point `(current, value)`: `(3600 - t) % 3600` for
///   `t = atan2(value, current) / -π * 1800`, in `0..3600`, 0
///   for the origin;
/// - `10` / `11` the sine / cosine of the angle `value`, times 1,000;
/// - `12` the square root of `value` times 1,000, 0 below 0.
fn angle_function(op: i32, current: i32, value: i32) -> Option<i32> {
    let y = f64::from(value);
    let radians = y * ANGLE_PI / 1800.0;
    Some(match op {
        9 => angle_of(current, value),
        10 => truncate(radians.sin() * 1000.0),
        11 => truncate(radians.cos() * 1000.0),
        12 if value < 0 => 0,
        12 => truncate(y.sqrt() * 1000.0),
        _ => return None,
    })
}

/// `current ?= value` for assignment code `op` of a 250 command (bits 4..8):
/// `0` =, `1` +=, `2` -=, `3` *=, `4` /=, `5` %=, `6` at least, `7` at
/// most, `8` absolute value, `9..=12` the angle functions
/// ([`angle_function`]). `None` for other codes and division by 0.
fn assign(op: i32, current: i32, value: i32) -> Option<i32> {
    match op {
        0 => Some(value),
        1 => Some(current.wrapping_add(value)),
        2 => Some(current.wrapping_sub(value)),
        3 => Some(current.wrapping_mul(value)),
        4 => (value != 0).then(|| current.wrapping_div(value)),
        5 => (value != 0).then(|| current.wrapping_rem(value)),
        6 => Some(current.max(value)),
        7 => Some(current.min(value)),
        8 => Some(value.wrapping_abs()),
        _ => angle_function(op, current, value),
    }
}

/// Command 121 low-byte flags.
mod variable_flags {
    /// Limit the result to ±999,999.
    pub const CLAMP: i32 = 0x01;
    /// Real-number calculation, truncated toward 0.
    pub const REAL: i32 = 0x02;
    /// `a` is a number, never read as a variable.
    pub const A_LITERAL: i32 = 0x04;
    /// `b` is a number, never read as a variable.
    pub const B_LITERAL: i32 = 0x08;
    /// Store into the variable whose reference `dest` holds.
    pub const DEST_INDIRECT: i32 = 0x10;
    /// Read `a` once more: its value is a variable reference.
    pub const A_INDIRECT: i32 = 0x20;
    /// Read `b` once more: its value is a variable reference.
    pub const B_INDIRECT: i32 = 0x40;
    /// Every low-byte flag Game.exe reads.
    pub const KNOWN: i32 = 0x7F;
}

/// Integer results of 121 saturate to `±LIMIT` (Game.exe computes in 64
/// bits and clamps every `+ - *`).
const VARIABLE_LIMIT: i64 = 2_000_000_000;
/// The bound of [`variable_flags::CLAMP`].
const VARIABLE_CLAMP_LIMIT: i32 = 999_999;
/// Smallest variable reference; an indirect read of anything lower is an
/// error in Game.exe.
const FIRST_REFERENCE: i32 = 1_000_000;

/// `value` saturated to `±VARIABLE_LIMIT`.
fn saturate(value: i64) -> i32 {
    i32::try_from(value.clamp(-VARIABLE_LIMIT, VARIABLE_LIMIT)).unwrap_or(0)
}

/// `value` truncated toward 0 and saturated (Game.exe converts with
/// `vcvttpd2qq`, then clamps).
fn truncate(value: f64) -> i32 {
    // `as` saturates out-of-range doubles and maps NaN to 0.
    #[allow(clippy::cast_possible_truncation)]
    saturate(value.trunc() as i64)
}

/// The divisor Game.exe uses for `divisor`: 0 divides by 1.
fn nonzero(divisor: i32) -> i32 {
    if divisor == 0 { 1 } else { divisor }
}

/// `a ? b` for operator code `op` (bits 12..16 of a 121 command): `0` +,
/// `1` -, `2` *, `3` /, `4` %, `5` bitwise and, `6` a random value from `a`
/// to `b` (both included, either order), `7` or, `8` xor, `9` shift `a` left
/// by `b` (right by `-b`), modulo 32, anything above that `a` alone. `+ - *`
/// saturate; dividing by 0 divides by 1.
fn combine(op: i32, a: i32, b: i32, random: &mut dyn RandomSource) -> Option<i32> {
    let (wide_a, wide_b) = (i64::from(a), i64::from(b));
    Some(match op {
        0 => saturate(wide_a + wide_b),
        1 => saturate(wide_a - wide_b),
        2 => saturate(wide_a * wide_b),
        3 => saturate(wide_a / i64::from(nonzero(b))),
        4 => saturate(wide_a % i64::from(nonzero(b))),
        5 => a & b,
        6 => random.range_inclusive(a, b),
        7 => a | b,
        8 => a ^ b,
        9 => shift(a, b),
        // Game.exe's table ends at 9: a larger operator (the editor writes 15
        // for "no second operation") bypasses it and the value is `a`.
        _ => a,
    })
}

/// `a << b` for `b >= 0`, else the arithmetic `a >> -b`, the count modulo
/// 32.
fn shift(a: i32, b: i32) -> i32 {
    let count = b.unsigned_abs() % 32;
    if b < 0 {
        a >> count
    } else {
        a.wrapping_shl(count)
    }
}

/// [`combine`] in real numbers (flag [`variable_flags::REAL`]): `+ - * /`
/// keep fractions, the product saturates; the other operators are integer.
fn combine_real(op: i32, a: i32, b: i32, random: &mut dyn RandomSource) -> Option<f64> {
    let (real_a, real_b) = (f64::from(a), f64::from(b));
    Some(match op {
        0 => real_a + real_b,
        1 => real_a - real_b,
        2 => f64::from(saturate(i64::from(a) * i64::from(b))),
        3 => real_a / f64::from(nonzero(b)),
        _ => f64::from(combine(op, a, b, random)?),
    })
}

/// `current ?= value` for assignment code `op` (bits 8..12 of a 121
/// command): `0` =, `1` +=, `2` -=, `3` *=, `4` /=, `5` %=, `6` at least,
/// `7` at most, `8` absolute value, `9..=12` the angle functions
/// ([`angle_function`]). Saturates; dividing by 0 divides by 1. `None` for
/// other codes.
fn assign_variable(op: i32, current: i32, value: i32) -> Option<i32> {
    let (wide_current, wide_value) = (i64::from(current), i64::from(value));
    Some(match op {
        0 => value,
        1 => saturate(wide_current + wide_value),
        2 => saturate(wide_current - wide_value),
        3 => saturate(wide_current * wide_value),
        4 => saturate(wide_current / i64::from(nonzero(value))),
        5 => saturate(wide_current % i64::from(nonzero(value))),
        6 => current.max(value),
        7 => current.min(value),
        8 => value.wrapping_abs(),
        _ => return angle_function(op, current, value),
    })
}

/// [`assign_variable`] in real numbers, truncated toward 0: `= += -= *= /= %=`
/// (a `*=` by a factor that saturates multiplies by 1, a `/=` or `%=` by 0
/// divides by 1, as Game.exe does); the angle functions 9..=12 take the value
/// truncated, as their integer reads do (not confirmed for real numbers).
/// `None` for the other codes (not decoded).
fn assign_real(op: i32, current: i32, value: f64) -> Option<i32> {
    let current_real = f64::from(current);
    Some(match op {
        0 => truncate(value),
        1 => truncate(current_real + value),
        2 => truncate(current_real - value),
        3 => {
            let factor = if i64::from(truncate(value)).abs() == VARIABLE_LIMIT {
                1.0
            } else {
                value
            };
            truncate(current_real * factor)
        }
        4 => truncate(current_real / if value == 0.0 { 1.0 } else { value }),
        // The remainder keeps the dividend's sign; a divisor of 0 acts as 1.
        5 => truncate(current_real % if value == 0.0 { 1.0 } else { value }),
        9..=12 => return angle_function(op, current, truncate(value)),
        _ => return None,
    })
}

/// The integer value of operand `raw`: a number, a variable, or a string
/// variable read as a decimal number (Game.exe parses it with `atoi`).
fn operand(scope: &Scope<'_>, raw: i32) -> i32 {
    scope
        .get_string(raw)
        .map_or_else(|| scope.get_int(raw), |text| parse_leading_int(&text))
}

/// `text` as C's `atoi` reads it: leading white space, an optional sign,
/// then digits up to the first other character; 0 without digits.
pub(crate) fn parse_leading_int(text: &str) -> i32 {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i64, |n, d| {
            (n * 10 + i64::from(d - b'0')).min(i64::from(i32::MAX) + 1)
        });
    let value = if negative { -magnitude } else { magnitude };
    i32::try_from(value).unwrap_or(if negative { i32::MIN } else { i32::MAX })
}

/// Operand `raw` under its literal (`literal`) and indirect (`indirect`)
/// flags; `None` for an indirect value below the variable references.
fn flagged_operand(scope: &Scope<'_>, raw: i32, literal: bool, indirect: bool) -> Option<i32> {
    let value = if literal { raw } else { operand(scope, raw) };
    if !indirect {
        return Some(value);
    }
    (value >= FIRST_REFERENCE).then(|| operand(scope, value))
}

/// Command 121: `[dest, a, b, flags]`, confirmed in Game.exe and
/// matched against the comments next to the Sample Game's 4,148 variable
/// operations. Bits 12..16 of `flags` combine `a` and `b` ([`combine`]);
/// bits 8..12 apply the result to `dest` ([`assign_variable`]); the low
/// byte holds [`variable_flags`]:
///
/// - `0x04` / `0x08`: `a` / `b` is a plain number ("1100000000" and
///   "1000000" in CE 79, `C[11] = 1600000 + C[0]` in CE 37);
/// - `0x10` / `0x20` / `0x40`: `dest` / `a` / `b` hold a variable reference
///   to read or write through (CE 37 "Select an enemy group at random":
///   `C[12] = *C[11]`; CE 39 sets the leader's direction `*C[10] = 4`); an
///   indirect value below 1,000,000 is an error in Game.exe, skipped here;
/// - `0x02`: real-number calculation, truncated toward 0 ("C[34] *= Attack
///   / 100" in CE 165);
/// - `0x01`: limit the result to ±999,999 (HP / SP recovery in CE 165).
///
/// Operands that name a string variable are parsed as numbers.
///
/// Bit 16 with a fifth argument `n` applies the operation to the `n + 1`
/// variables `dest..=dest + n`: the Base System divides positions kept in
/// tenths that way ("X, Y, width, height" is `[C22, 10, 0, 0x10400, 3]`)
/// and sets "Color R, G, B" to 100 with `[C53, 100, 0, 0x10000, 2]`; each of
/// its 72 range operations covers exactly the variables named for it.
/// Operands are read, and random values rolled, once per variable (Game.exe
/// loops over the whole operation).
///
/// Game.exe also keeps a precompiled fast path for plain operations that
/// wraps instead of saturating; which commands take it is not confirmed.
///
/// A combine operator above 9 is the editor's "no second operation" (it
/// writes 15 for the unary assignments 8..12): the value is operand A, and
/// Angle (9) then reads A and B as X and Y.
///
/// Skipped (false): bit 7 and bits above 16, the other-event `dest` form,
/// real-number `%=` and the rest (the angle assignments 9..12 take the
/// truncated value), and indirect references below 1,000,000.
fn apply_variable_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    random: &mut dyn RandomSource,
) -> bool {
    use variable_flags::{
        A_INDIRECT, A_LITERAL, B_INDIRECT, B_LITERAL, CLAMP, DEST_INDIRECT, KNOWN, REAL,
    };
    let Some((&[dest, a, b, flags], extra)) = command.int_args.split_first_chunk::<4>() else {
        return false;
    };
    // The editor pads the arguments with trailing zeroes; Game.exe reads the
    // count only when the range flag is set, and ignores the rest.
    let count = if flags & VARIABLE_RANGE_FLAG != 0 {
        match extra.first().copied() {
            Some(n) if (0..MAX_VARIABLE_RANGE).contains(&n) => n,
            _ => return false,
        }
    } else {
        0
    };
    if flags & !(0xFF00 | VARIABLE_RANGE_FLAG | KNOWN) != 0 {
        return false;
    }
    let has = |flag: i32| flags & flag != 0;
    let (combine_op, assign_op) = ((flags >> 12) & 0x0F, (flags >> 8) & 0x0F);
    for offset in 0..=count {
        let mut target = dest.saturating_add(offset);
        if has(DEST_INDIRECT) {
            target = scope.get_int(target);
            if target < FIRST_REFERENCE {
                return false;
            }
        }
        let (Some(a), Some(b)) = (
            flagged_operand(scope, a, has(A_LITERAL), has(A_INDIRECT)),
            flagged_operand(scope, b, has(B_LITERAL), has(B_INDIRECT)),
        ) else {
            return false;
        };
        let current = scope.get_int(target);
        let result = if assign_op == 9 && combine_op > 9 {
            // Angle with no second operation: `a` and `b` are X and Y, and
            // the destination only receives the angle.
            Some(angle_of(a, b))
        } else if has(REAL) {
            combine_real(combine_op, a, b, random)
                .and_then(|value| assign_real(assign_op, current, value))
        } else {
            combine(combine_op, a, b, random)
                .and_then(|value| assign_variable(assign_op, current, value))
        };
        let Some(mut result) = result else {
            return false;
        };
        if has(CLAMP) {
            result = result.clamp(-VARIABLE_CLAMP_LIMIT, VARIABLE_CLAMP_LIMIT);
        }
        scope.set_int(target, result);
    }
    true
}

/// Counts `cost` more commands for this interpreter and for the frame
/// (`sys 108`, Game.exe's global counter, which every interpreter feeds).
fn charge_commands(executed: &mut u64, variables: &mut VariableStore, cost: u64) {
    *executed = executed.saturating_add(cost);
    let cost = u32::try_from(cost).unwrap_or(u32::MAX);
    variables.frame_commands = variables.frame_commands.saturating_add(cost);
}

/// The extra commands command 122 counts for its operation: the file and
/// regex forms are heavy ([`HEAVY_IO_COMMAND_COST`]).
fn string_operation_cost(command: &EventCommand) -> u64 {
    let flags = command.int_args.get(1).copied().unwrap_or(0);
    match flags & STRING_OPERATION {
        STRING_LOAD_FILE
        | STRING_SAVE_FILE
        | STRING_LOAD_DECRYPT
        | STRING_REGEX_REPLACE
        | STRING_REGEX_EXTRACT_ALL
        | STRING_REGEX_EXTRACT_ONE => HEAVY_IO_COMMAND_COST,
        _ => 0,
    }
}

/// What command 122 reads besides the scope: the special commands' sources
/// without the databases, which the scope holds.
struct StringSources<'a> {
    common_events: &'a CommonEvents,
    map_events: &'a [(u32, String)],
    host: &'a StringServices,
    /// The map the path search reads, and the map event running.
    map: &'a MapInfo,
    this_event: Option<u32>,
    pictures: &'a Pictures,
}

/// Runs the special command `text` (string-op source `<<…>>`) and gives its
/// answer; the path a `FIND_PATH_DIR` stores in an XY array (`/XY=`,
/// `/XYN=`) is stored here, once the command has read the databases.
fn run_special(scope: &mut Scope<'_>, sources: &StringSources<'_>, text: &str) -> Option<String> {
    let special = SpecialSources {
        common_events: sources.common_events,
        map_events: sources.map_events,
        databases: scope.databases(),
        host: sources.host,
        map: sources.map,
        this_event: sources.this_event,
        pictures: sources.pictures,
    };
    let (answer, path) = run_special_command_xy(text, &special)?;
    if let Some(path) = path {
        scope.dbs.xy_arrays.store_path(&path);
    }
    Some(answer)
}

/// Command 122, `[dest, flags, ..]`. The low nibble of `flags` picks the source:
///
/// - `0`: the literal `str_args[0]` (empty without one), its value codes
///   expanded first: Sample Game "Cook" sets a choice text,
///   CE 179 adds "\n\cself[8] ..." to the enemy name;
/// - `1`: the string variable `int_args[2]`, as it is: CE 182
///   copies `C[5]` into `C[9]`, CE 70 / 186 cut the first line of `C[7]`;
/// - `2`: the same, or, when `int_args[2]` is a number variable,
///   the string variable its value names.
///
/// `flags & 0x40F00` is the operation ([`string_result`]); `0x10` makes
/// the destination the variable `dest`'s value names. The result is
/// stored in `dest` ([`store_string_result`]): as a string,
/// or, for a number variable, read with `atoi`. The cutting
/// operations also store what is left in a source variable.
///
/// Three operations reach beyond the variables:
/// - `0x40200`: the source must start `<<` (else it becomes `<<Error>>
///   Missing "<<"`, a line break and the source, with an error window
///   not shown); the special command handler replaces it
///   ([`run_special_command`]); then (version 340 and up) its value codes
///   are expanded again, and it is stored;
/// - Load File `0x500`: the file the source names, decoded by the fourth
///   number ([`decode_file`]) and value-expanded, is stored; an empty name
///   stores `<NoFile>`; a file the host does not have leaves the
///   destination as it was. A
///   name starting `<<` goes to the special commands, as `0x40200` does;
/// - Save to File `0x600`: the destination's text is written to the file
///   the source names ([`encode_file`]), unless [`may_save_to`] refuses
///   it; nothing is stored.
///
/// Not modelled (the command is skipped, false): the file list and the
/// encrypted forms, the other `0x40000` forms, special commands the
/// engine does not know, and the `\` markers Game.exe puts in place before
/// searching. Source 3 (keyboard input) is
/// [`open_text_input`]'s.
/// What Game.exe reads from a command 122 source "variable named by" when the
/// variable it lands on is not a string one.
const STRING_SOURCE_ERROR: &str = "<<\"ERROR\">>";

fn apply_string_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
) -> bool {
    let (Some(&dest), Some(flags)) = (command.int_args.first(), command.int_args.get(1).copied())
    else {
        return false;
    };
    let operation = flags & STRING_OPERATION;
    if !matches!(
        operation,
        STRING_ASSIGN
            | STRING_APPEND
            | STRING_COPY_FIRST_LINE
            | STRING_CUT_FIRST_LINE
            | STRING_CUT_FIRST_CHARACTER
            | STRING_CUT_LAST_CHARACTER
            | STRING_LOAD_FILE
            | STRING_SAVE_FILE
            | STRING_REMOVE_ALL
            | STRING_REPLACE
            | STRING_CUT_UP_TO
            | STRING_CUT_AFTER
            | STRING_SPECIAL
            | STRING_LIST_FOLDER
            | STRING_LOAD_DECRYPT
    ) {
        return false;
    }
    let dest = if flags & STRING_INDIRECT_DEST != 0 {
        variable_named_by(scope, dest)
    } else {
        dest
    };
    let literal = |scope: &Scope<'_>, slot: usize| {
        let raw = command.str_args.get(slot).map_or("", |s| s.as_str());
        expand_values(raw, |name, arg| scope.value(name, arg))
    };
    // The source, and the string variable it came from (for the cuts).
    let (source, origin) = match flags & 0x0F {
        0 => (literal(scope, 0), None),
        1 => {
            let Some(&src) = command.int_args.get(2) else {
                return false;
            };
            match scope.get_string(src) {
                Some(text) => (text, Some(src)),
                None => return false,
            }
        }
        2 => {
            let Some(&src) = command.int_args.get(2) else {
                return false;
            };
            let src = match scope.get_string(src) {
                Some(_) => src,
                None => variable_named_by(scope, src),
            };
            // A variable that is not a string one reads as Game.exe's error
            // text, and the command still runs.
            match scope.get_string(src) {
                Some(text) => (text, Some(src)),
                None => (STRING_SOURCE_ERROR.to_string(), None),
            }
        }
        _ => return false,
    };
    // `+=`, Save to File, Remove All, Replace and the cuts by a string read
    // the destination first; the result is appended to it.
    let reads_dest = matches!(
        operation,
        STRING_APPEND
            | STRING_SAVE_FILE
            | STRING_REMOVE_ALL
            | STRING_REPLACE
            | STRING_CUT_UP_TO
            | STRING_CUT_AFTER
    );
    let current = if reads_dest {
        match scope.get_string(dest) {
            Some(text) => text,
            None => return false,
        }
    } else {
        String::new()
    };
    // The fourth number: a file's encoding.
    let encoding = command.int_args.get(3).copied().unwrap_or(0);
    let expanded =
        |scope: &Scope<'_>, text: &str| expand_values(text, |name, arg| scope.value(name, arg));
    let value = match operation {
        STRING_SPECIAL => {
            let answer = if source.starts_with("<<") {
                match run_special(scope, sources, &source) {
                    Some(answer) => answer,
                    None => return false,
                }
            } else {
                format!("<<Error>> Missing \"<<\"\n{source}")
            };
            current + &expanded(scope, &answer)
        }
        STRING_LOAD_FILE => {
            if source.starts_with("<<") {
                // A name starting `<<` is a special command, as for `0x40200`.
                let Some(answer) = run_special(scope, sources, &source) else {
                    return false;
                };
                current + &expanded(scope, &answer)
            } else if source.is_empty() {
                // An empty name answers `<NoFile>` (Game.exe 3.730 and up
                // test the name before opening it, with no version gate in
                // the handler; before 3.730 it was a "path too long" error).
                STRING_NO_FILE.to_owned()
            } else {
                let Some(bytes) = sources.host.read_file(&source) else {
                    return true;
                };
                current + &expanded(scope, &decode_file(&bytes, encoding))
            }
        }
        STRING_LIST_FOLDER => {
            let folder = source.trim_end_matches(['/', '\\']);
            let names = (!folder.is_empty())
                .then(|| sources.host.list_folder(folder))
                .flatten();
            names.map_or_else(|| STRING_FOLDER_ERROR.to_owned(), |names| names.join("\n"))
        }
        STRING_LOAD_DECRYPT => sources.host.read_file(&source).map_or_else(
            || STRING_NO_FILE.to_owned(),
            |bytes| decode_file(&bytes, encoding),
        ),
        STRING_SAVE_FILE => {
            if may_save_to(&source) {
                sources
                    .host
                    .write_file(&source, &encode_file(&current, encoding));
            }
            return true;
        }
        _ => {
            let replacement = literal(scope, 1);
            let (value, rest) = string_result(operation, current, source, &replacement);
            if let (Some(rest), Some(origin)) = (rest, origin) {
                scope.set_string(origin, &rest);
            }
            value
        }
    };
    store_string_result(scope, dest, &value);
    true
}

/// Command 122's store: `value` into the string `dest`
/// refers to, or `atoi(value)` into a number variable.
fn store_string_result(scope: &mut Scope<'_>, dest: i32, value: &str) {
    if !scope.set_string(dest, value) {
        scope.set_int(dest, parse_leading_int(value));
    }
}

/// Command 122 with source 3, keyboard input, for `=` and `+=`: the destination (`0x10`: the one its value
/// names) gets what the operation makes of an empty source, its text
/// before (`+=`) or nothing (`=`); the input opens, and the event waits
/// until the host answers ([`TextInput`]), then the typed text is appended
/// (a cancel leaves it). The third number is the length (a variable's
/// value when it refers to one); flag `0x1000` lets the cancel key end the
/// input, `0x2000` shows the destination's text first. `None` (skipped)
/// for the other operations, which Game.exe would also run on the empty
/// source.
fn open_text_input(
    command: &EventCommand,
    scope: &mut Scope<'_>,
) -> Option<(TextWait, TextInputRequest)> {
    let (&dest, &flags) = (command.int_args.first()?, command.int_args.get(1)?);
    let operation = flags & STRING_OPERATION;
    if !matches!(operation, STRING_ASSIGN | STRING_APPEND) {
        return None;
    }
    let dest = if flags & STRING_INDIRECT_DEST != 0 {
        variable_named_by(scope, dest)
    } else {
        dest
    };
    let before = scope.get_string(dest);
    let stored = if operation == STRING_APPEND {
        before.clone()?
    } else {
        String::new()
    };
    let max_chars = command
        .int_args
        .get(2)
        .map_or(0, |&raw| operand(scope, raw));
    let request = TextInputRequest {
        max_chars,
        initial: (flags & STRING_INPUT_INITIAL_TEXT != 0).then(|| before.unwrap_or_default()),
        cancellable: flags & STRING_INPUT_CANCELLABLE != 0,
    };
    store_string_result(scope, dest, &stored);
    Some((TextWait { dest, stored }, request))
}

/// The variable a reference names: the value of variable `raw`, or `raw`
/// itself below the variable references.
fn variable_named_by(scope: &Scope<'_>, raw: i32) -> i32 {
    if raw >= FIRST_REFERENCE {
        scope.get_int(raw)
    } else {
        raw
    }
}

/// Command 122's operation `operation` on the destination's text
/// `current` (empty unless the operation reads it) and the source text:
/// the destination's new text, and for the cuts what is left of the
/// source.
///
/// - `=` / `+=`: `current + source`;
/// - Copy / Cut First Line: the source up to its first `\n`
///   (a `\r` before it stays), all of it without one; the cut leaves what
///   follows the `\n` (nothing without one);
/// - Cut First Character: its first character (UTF-8: 1 to 4
///   bytes by the lead byte); the cut leaves the rest;
/// - Cut Last Character: its last character; the cut leaves the rest;
/// - Remove All ([`remove_all`]);
/// - Replace: each occurrence of the source, searched from
///   the start and then from past the text put in, becomes `replacement`
///   (`str_args[1]`, value codes expanded);
/// - Cut Up To / Cut After: the text before / after
///   the first occurrence of the source, else `<<NotFound>>`.
///
/// An empty search text leaves Remove All and Replace as they are (Game.exe
/// would search forever); the cuts find it at the start, as `find` does.
fn string_result(
    operation: i32,
    current: String,
    source: String,
    replacement: &str,
) -> (String, Option<String>) {
    match operation {
        STRING_COPY_FIRST_LINE | STRING_CUT_FIRST_LINE => {
            let (line, rest) = match source.find('\n') {
                Some(at) => (source[..at].to_owned(), source[at + 1..].to_owned()),
                None => (source, String::new()),
            };
            let rest = (operation == STRING_CUT_FIRST_LINE).then_some(rest);
            (line, rest)
        }
        STRING_CUT_FIRST_CHARACTER => {
            let at = source.chars().next().map_or(0, char::len_utf8);
            (source[..at].to_owned(), Some(source[at..].to_owned()))
        }
        STRING_CUT_LAST_CHARACTER => {
            let at = source
                .char_indices()
                .last()
                .map_or(source.len(), |(i, _)| i);
            (source[at..].to_owned(), Some(source[..at].to_owned()))
        }
        STRING_REMOVE_ALL => (remove_all(current, &source), None),
        STRING_REPLACE => (replace_all(current, &source, replacement), None),
        STRING_CUT_UP_TO => match current.find(&source) {
            Some(at) => (current[..at].to_owned(), None),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        STRING_CUT_AFTER => match current.find(&source) {
            Some(at) => (current[at + source.len()..].to_owned(), None),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        _ => (current + &source, None),
    }
}

/// `text` with every `part` replaced by `with`, as Game.exe's "Replace"
/// does it: find from the start, replace, find again from just
/// past the text put in. An empty `part` leaves `text` as it is.
fn replace_all(mut text: String, part: &str, with: &str) -> String {
    if part.is_empty() {
        return text;
    }
    let mut from = 0;
    while let Some(found) = text.get(from..).and_then(|tail| tail.find(part)) {
        let at = from + found;
        text.replace_range(at..at + part.len(), with);
        from = at + with.len();
    }
    text
}

/// `text` without `part`, as Game.exe's "Remove All" removes
/// it: search from the start, remove, search again, so an occurrence formed
/// by a removal goes too. An empty `part` leaves `text` as it is (Game.exe
/// would search forever).
fn remove_all(mut text: String, part: &str) -> String {
    if part.is_empty() {
        return text;
    }
    while let Some(at) = text.find(part) {
        text.replace_range(at..at + part.len(), "");
    }
    text
}

/// Command 250: `[type, data, field, flags, value]`, with names in
/// `str_args[1..4]`. Decoded from the Sample Game's 3,000-odd database
/// operations against the databases that hold each named type:
///
/// - bits 8..12: the database ([`DbKind`]: 0 variable, 1 system, 2 user);
/// - bits 12..16: `1` reads the cell into reference `value` (applying the
///   [`assign`] operator to it), `0` writes `value` to the cell (applying the
///   operator to the cell);
/// - bits 4..8: the [`assign`] operator ("between 0 and the maximum
///   quantity" is `6` with 0, then `7` with the maximum);
/// - bits 0..4: `0` numbers, or `2` writing the literal `str_args[0]` to a
///   string cell (`=` or `+=`);
/// - bits 16, 17, 18: type, data, field given by name (else by index; the
///   indices resolve as references).
///
/// Other forms are skipped (false).
fn apply_database_operation(command: &EventCommand, scope: &mut Scope<'_>) -> bool {
    let args = &command.int_args;
    let (Some(&flags), Some(kind)) = (
        args.get(3),
        args.get(3)
            .and_then(|flags| DbKind::from_code((flags >> 8) & 0x0F)),
    ) else {
        return false;
    };
    if flags >> 19 != 0 {
        return false;
    }
    let name = |bit: i32, slot: usize| {
        (flags & (1 << (16 + bit)) != 0)
            .then(|| command.str_args.get(slot).map(|s| s.as_str()))
            .flatten()
    };
    let index = |slot: usize| args.get(slot).map_or(-1, |&raw| scope.get_int(raw));
    let address = DbAddress {
        type_name: name(0, 1),
        type_index: index(0),
        data_name: name(1, 2),
        data_index: index(1),
        field_name: name(2, 3),
        field_index: index(2),
    };
    let op = (flags >> 4) & 0x0F;
    let mode = (flags >> 12) & 0x0F;
    if mode == 0 && [args.get(1), args.get(2)].contains(&Some(&DB_RESET)) {
        return reset_database(&address, kind, scope.dbs);
    }
    match (mode, flags & 0x0F) {
        // Read the cell into `value`; Game.exe does not look at the low
        // nibble of a read's flags.
        (1, _) => {
            let Some(&dest) = args.get(4) else {
                return false;
            };
            match scope.dbs.get(kind, &address) {
                Some(DbCell::Int(cell)) => {
                    if let Some(result) = assign(op, scope.get_int(dest), cell) {
                        scope.set_int(dest, result);
                    }
                }
                Some(DbCell::Str(cell)) => match op {
                    0 => {
                        // A number takes the index of the field whose name a
                        // read of data `-3` gives (Game.exe, command 250).
                        let field = (address.data_index == DB_FIELD_NAME_DATA
                            && address.data_name.is_none()
                            && address.field_name.is_none())
                        .then_some(address.field_index)
                        .filter(|field| *field >= 0);
                        if !scope.set_string(dest, &cell)
                            && let Some(field) = field
                        {
                            scope.set_int(dest, field);
                        }
                    }
                    1 => {
                        let mut current = scope.get_string(dest).unwrap_or_default();
                        current.push_str(&cell);
                        scope.set_string(dest, &current);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        // Write `value` (a number, or a string reference) to the cell.
        (0, 0) => {
            let Some(&raw) = args.get(4) else {
                return false;
            };
            let cell = match scope.dbs.get(kind, &address) {
                Some(DbCell::Int(cell)) => assign(op, cell, scope.get_int(raw)).map(DbCell::Int),
                Some(DbCell::Str(cell)) => scope.get_string(raw).and_then(|text| {
                    let text = expand_values(&text, |name, arg| scope.value(name, arg));
                    string_op(op, cell, &text)
                }),
                None => None,
            };
            if let Some(cell) = cell {
                scope.dbs.set(kind, &address, cell);
            }
        }
        // Write the literal string.
        (0, 2) => {
            let text = command.str_args.first().map_or("", |s| s.as_str());
            let text = expand_values(text, |name, arg| scope.value(name, arg));
            if let Some(DbCell::Str(cell)) = scope.dbs.get(kind, &address)
                && let Some(cell) = string_op(op, cell, &text)
            {
                scope.dbs.set(kind, &address, cell);
            }
        }
        _ => return false,
    }
    true
}

/// The database a command 255 / 257 reads: bits 8..12 of its flags, the user
/// database when they name none of the three.
fn read_kind(flags: i32) -> DbKind {
    DbKind::from_code((flags >> 8) & 0x0F).unwrap_or(DbKind::User)
}

/// The database a command 251 / 252 changes: bits 8..12 of its flags, the
/// variable database (the one that changes at run time) when they name none
/// of the three.
fn write_kind(flags: i32) -> DbKind {
    DbKind::from_code((flags >> 8) & 0x0F).unwrap_or(DbKind::Variable)
}

/// The type name of a command 251 / 252 / 255 / 257: `str_args[1] ` when bit
/// 16 of the flags gives the type by name.
fn type_name_arg(command: &EventCommand, flags: i32) -> Option<&str> {
    (flags & (1 << 16) != 0)
        .then(|| command.str_args.get(1).map(|s| s.as_str()))
        .flatten()
}

/// A cell address of `type_index` (resolved by the caller), with no names but
/// the type's.
fn indexed_address(
    type_name: Option<&str>,
    type_index: i32,
    data: i32,
    field: i32,
) -> DbAddress<'_> {
    DbAddress {
        type_name,
        type_index,
        data_name: None,
        data_index: data,
        field_name: None,
        field_index: field,
    }
}

/// Command 255: `[field, row, type, flags, dest]`. Reads the cell into
/// `dest` (a number or a string, as the cell holds). Corpus shape: a
/// 3.3 action game's CE 78 `[18, 1600015, 1, 70400, 1600010]`. Field, row and type
/// resolve as references; the flags give the database in bits 8..12 (the user
/// database when they name none of the three; 70400 holds 3) and the type by
/// name in bit 16. A cell that does not exist leaves `dest` alone.
fn apply_database_query(command: &EventCommand, scope: &mut Scope<'_>) -> bool {
    let [field, row, type_index, flags, dest, ..] = command.int_args.as_slice() else {
        return false;
    };
    let address = indexed_address(
        type_name_arg(command, *flags),
        scope.get_int(*type_index),
        scope.get_int(*row),
        scope.get_int(*field),
    );
    match scope.dbs.get(read_kind(*flags), &address) {
        Some(DbCell::Int(value)) => scope.set_int(*dest, value),
        Some(DbCell::Str(text)) => scope.set_string(*dest, &text),
        None => false,
    };
    true
}

/// Most rows command 252 inserts or deletes at once.
const MAX_DYNAMIC_ROWS: i32 = 100;

/// Command 252: `[type, row, source, flags, count]` (confirmed in Game.exe). The
/// action is `(flags >> 12) & 0x0F`: `0` inserts `count` default rows at
/// `row` (a row past the last appends), `1` deletes up to `count` rows from
/// `row`, `2` copies row `source` over row `row` (a destination past the
/// last row grows the type), `3` sorts `count` rows from `row` by the field
/// `source` (see `Databases::sort_rows`). For the other actions `count` is
/// held to `1..=100`. The type is given by name (bit 16, `str_args[1]`) or
/// index; the database is the one in bits 8..12 (the variable database
/// otherwise; a 3.3 game's CE 8 `[1, 1600015, 0, 69632, 1]` deletes the row
/// `C[15]` of type `InputTarget`, whose flags are `0x11000`).
/// Other actions are skipped (false).
fn apply_dynamic_rows(command: &EventCommand, scope: &mut Scope<'_>) -> bool {
    let [type_index, row, source, flags, count, ..] = command.int_args.as_slice() else {
        return false;
    };
    let kind = write_kind(*flags);
    let address = indexed_address(
        type_name_arg(command, *flags),
        scope.get_int(*type_index),
        -1,
        -1,
    );
    let Some(type_index) = scope.dbs.type_index(kind, &address) else {
        return false;
    };
    let wanted = scope.get_int(*count);
    let count = usize::try_from(wanted.clamp(1, MAX_DYNAMIC_ROWS)).unwrap_or(1);
    // A negative row names none: an insert appends, a delete does nothing.
    let row = usize::try_from(scope.get_int(*row)).unwrap_or(usize::MAX);
    match (*flags >> 12) & 0x0F {
        0 => scope.dbs.insert_rows(kind, type_index, row, count),
        1 => scope.dbs.remove_rows(kind, type_index, row, count),
        2 => {
            let source = usize::try_from(scope.get_int(*source)).ok();
            let target = (row != usize::MAX).then_some(row);
            // A source or target row that is missing copies nothing and
            // is not an error.
            if let Some((source, target)) = source.zip(target) {
                scope.dbs.copy_row(kind, type_index, source, target);
            }
            true
        }
        // Sort `count` rows from `row` by field `source` (not held to
        // `MAX_DYNAMIC_ROWS`; the rows there are bound it). Bits 20..24 of
        // the flags give the order: 1 descending, else ascending.
        3 => {
            let column = usize::try_from(scope.get_int(*source)).unwrap_or(usize::MAX);
            let descending = (*flags >> 20) & 0x0F == 1;
            let rows = usize::try_from(wanted).unwrap_or(0);
            // A negative start names no row, so there is nothing to sort.
            row == usize::MAX
                || scope
                    .dbs
                    .sort_rows(kind, type_index, row, rows, column, descending)
        }
        _ => false,
    }
}

/// The flag a CSV cell starts with when it holds the row's name (the export adds it at the end
/// of each row).
const CSV_DATA_NAME_FLAG: &str = "<<!--DATANAME--!>>";
/// What the export writes for a comma inside a row's name.
const CSV_COMMA: &str = "<<COMMA>>";

/// Command 251: `[type, _, _, flags, dest]` with the file in `str_args[0]`
/// (value codes expanded). Loads a `.csv` file into the type: the first
/// record is a header of field names and is skipped, then record `r`, column
/// `c` sets field `c` of row `r` (a number field takes the cells that parse
/// as numbers), the type growing to hold the rows. Cells follow RFC 4180
/// (quotes, doubled quotes, line breaks inside quotes), as a Pro game's
/// language files do. `dest` reads 0 once loaded, and -1 when the file is
/// missing, not a `.csv`, or no host reads files: the game goes on, as with
/// an optional translation file. A cell holding `<<!--DATANAME--!>>` gives its row a name (the text
/// after the flag, `<<COMMA>>` read as a comma) instead of setting a field. Provisional: how Game.exe treats surplus
/// stored rows, row names and the flags' other bits is not confirmed.
fn apply_database_file_io(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    strings: &StringServices,
) -> bool {
    let [type_index, _, _, flags, dest, ..] = command.int_args.as_slice() else {
        return false;
    };
    let path = command.str_args.first().map_or("", |s| s.as_str());
    let path = expand_values(path, |name, arg| scope.value(name, arg));
    let bytes = Some(&path)
        .filter(|path| path.to_ascii_lowercase().ends_with(".csv"))
        .and_then(|path| strings.read_file(path));
    let Some(bytes) = bytes else {
        scope.set_int(*dest, -1);
        return true;
    };
    let kind = write_kind(*flags);
    let type_name = type_name_arg(command, *flags);
    let type_index = scope.get_int(*type_index);
    let text = decode_file(&bytes, 0);
    // The header line names the fields; the records after it are the rows.
    for (row, record) in parse_csv(&text).iter().skip(1).enumerate() {
        let Ok(row) = i32::try_from(row) else {
            break;
        };
        let address = |field: i32| indexed_address(type_name, type_index, row, field);
        let Some(type_slot) = scope.dbs.type_index(kind, &address(0)) else {
            break;
        };
        // The type grows to hold the file's rows.
        let rows = scope.dbs.row_count(kind, type_slot).unwrap_or(0);
        let wanted = usize::try_from(row).map_or(0, |row| row + 1);
        if wanted > rows {
            scope.dbs.insert_rows(kind, type_slot, rows, wanted - rows);
        }
        // The cell flagged `<<!--DATANAME--!>>` is the row's name, not a field's: the cells
        // around it keep their field numbers.
        let mut cells = Vec::with_capacity(record.len());
        for cell in record {
            match cell.split_once(CSV_DATA_NAME_FLAG) {
                Some((_, name)) => {
                    let name = name.replace(CSV_COMMA, ",");
                    if let Ok(row) = usize::try_from(row) {
                        scope.dbs.set_data_name(kind, type_slot, row, &name);
                    }
                }
                None => cells.push(cell),
            }
        }
        for (field, cell) in cells.into_iter().enumerate() {
            let Some(is_string) = scope.dbs.field_is_string(kind, type_slot, field) else {
                break;
            };
            let value = if is_string {
                Some(DbCell::Str(cell.clone()))
            } else {
                cell.trim().parse().ok().map(DbCell::Int)
            };
            if let (Some(value), Ok(field)) = (value, i32::try_from(field)) {
                scope.dbs.set(kind, &address(field), value);
            }
        }
    }
    scope.set_int(*dest, 0);
    true
}

/// The records of CSV `text` (RFC 4180): cells split at commas, records at
/// line breaks, a quoted cell holding commas, line breaks and `""` for `"`.
/// A trailing line break ends the last record; it does not start another.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut pending = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        pending = true;
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, _) => cell.push(c),
            (false, '"') => quoted = true,
            (false, ',') => record.push(std::mem::take(&mut cell)),
            (false, '\r') => {}
            (false, '\n') => {
                record.push(std::mem::take(&mut cell));
                records.push(std::mem::take(&mut record));
                pending = false;
            }
            (false, _) => cell.push(c),
        }
    }
    if pending {
        record.push(cell);
        records.push(record);
    }
    records
}

/// Command 257: `[dest, weight_field, type, flags, count]`. Picks a row of
/// the type with chances proportional to the number in `weight_field`
/// (negative or missing weights count 0) and writes its index to `dest`, or
/// -1 when no row has weight. The database is the one in bits 8..12 (the
/// user database otherwise). `count` is not read.
fn apply_database_lottery(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    random: &mut dyn RandomSource,
) -> bool {
    let [dest, weight_field, type_index, flags, ..] = command.int_args.as_slice() else {
        return false;
    };
    let kind = read_kind(*flags);
    let type_name = type_name_arg(command, *flags);
    let type_index = scope.get_int(*type_index);
    let field = scope.get_int(*weight_field);
    let rows = scope
        .dbs
        .type_index(kind, &indexed_address(type_name, type_index, -1, -1))
        .and_then(|t| scope.dbs.row_count(kind, t))
        .unwrap_or(0);
    let weights: Vec<i64> = (0..rows)
        .map(|row| {
            let address = indexed_address(
                type_name,
                type_index,
                i32::try_from(row).unwrap_or(-1),
                field,
            );
            match scope.dbs.get(kind, &address) {
                Some(DbCell::Int(weight)) => i64::from(weight.max(0)),
                _ => 0,
            }
        })
        .collect();
    let total: i64 = weights.iter().sum();
    let picked = if total > 0 {
        let top = i32::try_from(total - 1).unwrap_or(i32::MAX);
        let mut roll = i64::from(random.range_inclusive(0, top));
        weights
            .iter()
            .position(|&weight| {
                roll -= weight;
                roll < 0
            })
            .and_then(|row| i32::try_from(row).ok())
            .unwrap_or(-1)
    } else {
        -1
    };
    scope.set_int(*dest, picked);
    true
}

/// Command 250's data or field index meaning "all" in a write.
const DB_RESET: i32 = -2;
/// Command 250's data index that reads a name instead of a cell.
const DB_FIELD_NAME_DATA: i32 = -3;

/// A command 250 write whose data or field is `-2`:
/// a reset to the field defaults, whatever the value,
/// operator and field. Data `-2` resets the whole type
/// ([`Databases::reset_variable_type`]), else field `-2` resets the row
/// ([`Databases::reset_variable_row`]). Both act on the variable database,
/// at the type index resolved in the database the flags
/// name. Sample Game CE 82 line 4 `[16, -2, 47, ..]` "empties the shop's
/// goods"; CE 144 line 11 `[10, C0, -2, ..]` clears a battle slot before
/// filling it.
fn reset_database(address: &DbAddress<'_>, kind: DbKind, dbs: &mut Databases) -> bool {
    let Some(type_index) = dbs.type_index(kind, address) else {
        return false;
    };
    if address.data_index == DB_RESET {
        dbs.reset_variable_type(type_index)
    } else {
        dbs.data_index(kind, address)
            .is_some_and(|row| dbs.reset_variable_row(type_index, row))
    }
}

/// `=` or `+=` (append) on a string cell.
fn string_op(op: i32, current: String, text: &str) -> Option<DbCell> {
    match op {
        0 => Some(DbCell::Str(text.to_owned())),
        1 => Some(DbCell::Str(current + text)),
        _ => None,
    }
}

/// What a command 140 asks for.
enum Sound {
    Effect(SoundEffect),
    /// A BGM change, with the BGM list row now playing (`None`: not a
    /// list row).
    Music(BgmChange, Option<i32>),
    /// A BGS change or a stop of sound effects.
    Request(AudioRequest),
    /// Nothing the engine does: preloading (action 1), freeing (2, 3), a
    /// row below -1.
    Nothing,
}

/// Command 140 header bits 0..4: the action ("Playback; Preload to Memory;
/// Manually Free Memory (SE Only); Unload All Unused Sounds").
pub(crate) const SOUND_PLAY: i32 = 0;
/// Command 140 header bits 4..8: the kind.
const SOUND_BGM: i32 = 0;
const SOUND_BGS: i32 = 1;
const SOUND_SE: i32 = 2;
/// System database type listing background sounds.
const BGS_LIST_TYPE: i32 = 2;
/// The row number `0xFFFF` stands for -1.
const SOUND_ROW_NONE: i32 = 0xFFFF;

/// Command 140, confirmed in Game.exe; `None`
/// for a row the list does not have.
///
/// `int_args[0]`: bits 0..4 the action, bits 4..8 the kind (0 BGM, 1 BGS,
/// 2 SE), bits 24..28 the source. Arguments resolve as references; those
/// past the command's end read 0.
///
/// - Source 0: row `(int_args[0] >> 8) & 0xFFFF`; source 1: row
///   `int_args[2]` (with action 2, row -1 does nothing);
///   source 2: the file `str_args[0]`, value codes expanded, volume
///   `int_args[4]` (0 reads 100 when Game.dat settings byte 39 is 1),
///   pitch `int_args[5]` (0 reads 100), both replaced by the file
///   string's own lines ([`parse_audio_spec`]; a string it refuses
///   is row -1); other sources: row -1.
/// - `int_args[1]`: the fade frames of music, the delay of a sound effect;
///   `int_args[3]` the start position (ms, MIDI ticks); `int_args[7]` the
///   pan (-255 .. 255); `int_args[8]` the BGS channel, `int_args[6]` the SE
///   channel (for a file of music or background sound, `int_args[6]` is its
///   loop start in ms, 0 taking the file's own tags; a list row has none).
/// - Only action 0 plays; actions 1..3 manage sound memory,
///   which the engine does not.
/// - Row `0xFFFF` is -1. Music row -1 fades out and stops; a lower row
///   changes nothing (Game.exe records it as the playing number). A sound
///   effect row of -1 or below stops the effects of its channel (-1: all)
///   after its delay.
/// - A list row plays with the row's volume and pitch, a pitch of 0
///   reading 100 and a volume of 0 reading 100 under settings byte 39
///   (confirmed for the BGM list, applied to the BGS
///   and SE lists alike, provisional).
fn sound_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    dbs: &Databases,
    zero_volume_is_full: bool,
) -> Option<Sound> {
    let args = &command.int_args;
    let header = *args.first()?;
    let (action, kind, source) = (header & 0x0F, (header >> 4) & 0x0F, (header >> 24) & 0x0F);
    let arg = |i: usize| args.get(i).map_or(0, |&raw| scope.get_int(raw));
    let full_if_zero = |percent: i32, rule: bool| if percent == 0 && rule { 100 } else { percent };
    let channel = match kind {
        SOUND_BGS => arg(8),
        SOUND_SE => arg(6),
        _ => 0,
    };
    let (file, volume, pitch, number, spec_loop) = match source {
        2 => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            let expanded = expand_values(raw, |name, arg| scope.value(name, arg));
            // the file's own lines replace the
            // command's settings, after the 0 → 100 rules. A string it
            // refuses registers as -1, which plays as row -1: a stop.
            match parse_audio_spec(&expanded) {
                Some(spec) => {
                    let volume = full_if_zero(arg(4), zero_volume_is_full);
                    let pitch = full_if_zero(arg(5), true);
                    (
                        Some(spec.file),
                        spec.volume.unwrap_or(volume),
                        spec.pitch.unwrap_or(pitch),
                        None,
                        spec.loop_start,
                    )
                }
                None => (None, 0, 0, Some(-1), None),
            }
        }
        0 => (None, 0, 0, Some((header >> 8) & 0xFFFF), None),
        1 => (None, 0, 0, Some(arg(2)), None),
        _ => (None, 0, 0, Some(-1), None),
    };
    if action != SOUND_PLAY {
        return Some(Sound::Nothing);
    }
    let number = number.map(|n| if n == SOUND_ROW_NONE { -1 } else { n });
    let (fade, start, pan) = (arg(1), arg(3), arg(7));
    let (file, volume, pitch) = match (file, number) {
        (Some(file), _) => (file, volume, pitch),
        (None, Some(-1)) => {
            let stop = BgmChange::Stop { fade };
            return Some(match kind {
                SOUND_BGM => Sound::Music(stop, None),
                SOUND_BGS => Sound::Request(AudioRequest::Bgs {
                    channel,
                    change: stop,
                }),
                SOUND_SE => Sound::Request(AudioRequest::StopSounds {
                    channel,
                    delay: u32::try_from(fade).unwrap_or(0),
                }),
                _ => Sound::Nothing,
            });
        }
        (None, Some(n)) if n < -1 => {
            return Some(if kind == SOUND_SE {
                Sound::Request(AudioRequest::StopSounds {
                    channel,
                    delay: u32::try_from(fade).unwrap_or(0),
                })
            } else {
                Sound::Nothing
            });
        }
        (None, n) => {
            let list = match kind {
                SOUND_BGM => BGM_LIST_TYPE,
                SOUND_BGS => BGS_LIST_TYPE,
                SOUND_SE => SE_LIST_TYPE,
                _ => return Some(Sound::Nothing),
            };
            list_entry(dbs, list, n?)?
        }
    };
    if file.is_empty() {
        return None;
    }
    // A file of music or background sound has its loop start in `int_args[6]`
    // (the sound effect's channel), unless its string gives one; 0 leaves
    // it to the file's own tags.
    let loop_start = match kind {
        SOUND_BGM | SOUND_BGS => spec_loop.unwrap_or_else(|| arg(6)).max(0),
        _ => 0,
    };
    let change = BgmChange::Play {
        file,
        volume,
        pitch,
        fade,
        start,
        loop_start,
        pan,
    };
    match kind {
        SOUND_BGM => Some(Sound::Music(change, number)),
        SOUND_BGS => Some(Sound::Request(AudioRequest::Bgs { channel, change })),
        SOUND_SE => {
            let BgmChange::Play { file, .. } = change else {
                return None;
            };
            Some(Sound::Effect(SoundEffect {
                delay: u32::try_from(fade).unwrap_or(0),
                channel,
                ..SoundEffect::from_percents(file, volume, pitch, pan_factor(pan))
            }))
        }
        _ => Some(Sound::Nothing),
    }
}

/// Command 151 header bit: "(Flash)".
const SCREEN_TONE_FLASH: i32 = 0x0100_0000;

/// Command 151, confirmed in Game.exe:
/// `(flash, percent, frames)`, for [`ScreenTone::flash`] when `flash`, else
/// [`ScreenTone::change`]; `None` for the forms not decoded.
///
/// `[colors, frames]`: bytes 0, 1, 2 of `colors` are red, green, blue in
/// percent (Sample Game Dungeon event 3 dims to `0x281E1E`, red 30, green
/// 30, blue 40, then back to `0x646464`). With three more arguments,
/// `[header, frames, red, green, blue]`, the colors are references. The
/// frames resolve as a reference. Bit 24 of the header makes it a flash
/// (the healing events' `0x0196C896`); both forms read the same way.
fn screen_tone_command(command: &EventCommand, scope: &Scope<'_>) -> Option<(bool, [i32; 3], i32)> {
    let args = &command.int_args;
    let header = *args.first()?;
    let frames = scope.get_int(*args.get(1)?);
    let percent = match args[..] {
        [_, _] => [0, 8, 16].map(|shift| (header >> shift) & 0xFF),
        [_, _, red, green, blue] => [red, green, blue].map(|raw| scope.get_int(raw)),
        _ => return None,
    };
    Some((header & SCREEN_TONE_FLASH != 0, percent, frames))
}

/// Command 270, confirmed in Game.exe, on the party's
/// sprites ([`Party`]). Bits 0..4 of `int_args[0]`:
///
/// - `1`: insert the sprite at position `int_args[1]` (1 the leader): the
///   literal `str_args[0]`, or with bit `0x100` the string `int_args[2]`
///   refers to (CE 80 "Update Party Sprites" inserts each member's `C[9]`
///   at `C[10]`);
/// - `4`: a party operation, bits 4..8 in the editor's order ("Push Members
///   to Front; Erase All Members; Warp All Followers to Leader; ..."): `1`
///   erases every slot (CE 80 line 12), `2` warps the followers to the
///   leader (CE 39, [`CharacterChange::WarpFollowers`]), `5` / `6`
///   make the hero transparent / opaque, `7` / `8` save and load the slots
///   `3` / `4` switch the followers' synchro with the hero on /
///   off and `9` / `10` their following.
///
/// Skipped (false): removing (`0`) and the other member operations (`2`,
/// `3`), the other party operations, positions outside 1..=6.
/// Command 160: `[kind, options]` or `[kind,
/// options, frames]`. `kind` is read as written; the frames are the low 16
/// bits of `options`, or the third argument resolved; bit 16 of `options`
/// is "(Wait)". Returns `(kind, frames, wait)`.
fn transition_command(command: &EventCommand, scope: &Scope<'_>) -> Option<(i32, i32, bool)> {
    let (&kind, &options) = (command.int_args.first()?, command.int_args.get(1)?);
    let frames = command
        .int_args
        .get(2)
        .map_or(options & TRANSITION_FRAMES, |&raw| scope.get_int(raw));
    Some((kind, frames, options & TRANSITION_WAIT != 0))
}

/// The character command 201's resolved first argument names:
/// `-2` the hero, `-1` the map event running (none when a
/// triggered common event runs), `n >= 0` map event `n`. `-3..=-7` name
/// followers 0..=4; lower values name nothing.
fn route_target(id: i32, running: EventScope) -> Option<RouteTarget> {
    match id {
        -2 => Some(RouteTarget::Hero),
        -1 => (running.event_id != NO_MAP_EVENT).then_some(RouteTarget::Event(running.event_id)),
        -7..=-3 => usize::try_from(-3 - id).ok().map(RouteTarget::Follower),
        _ => u32::try_from(id).ok().map(RouteTarget::Event),
    }
}

/// What a command 173 erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EraseTarget {
    /// The map event running the command.
    This(EraseRequest),
    /// The map event the target names, if it is one (`None`: a negative
    /// ID, which names none).
    Other(Option<EraseRequest>),
    /// The running event itself, when no map event runs it.
    NoEvent,
}

/// Command 173 "Erase Event": `[target,
/// frames]`. A literal target of -1 or below is the running event; any other target is resolved as a
/// reference and names a map event of the current map. `frames` is
/// resolved too, a negative count reading as 0.
fn erase_command(command: &EventCommand, scope: &Scope<'_>) -> Option<EraseTarget> {
    let &raw = command.int_args.first()?;
    let frames = command
        .int_args
        .get(1)
        .map_or(0, |&frames| scope.get_int(frames).max(0));
    if raw <= -1 {
        let running = scope.event;
        return Some(if running.event_id == NO_MAP_EVENT {
            EraseTarget::NoEvent
        } else {
            EraseTarget::This(EraseRequest {
                event_id: running.event_id,
                frames,
                map_id: Some(running.map_id),
            })
        });
    }
    let request = u32::try_from(scope.get_int(raw))
        .ok()
        .map(|event_id| EraseRequest {
            event_id,
            frames,
            map_id: None,
        });
    Some(EraseTarget::Other(request))
}

/// Command 221: `[dest, file, var, flags]`. `file`
/// naming a string is the save file's name (slot 0); otherwise its value is
/// the slot of `Save/SaveData<nn>.sav`. `var` is the variable read, or with
/// flags bit 0 the variable holding it. A string `dest` takes a string
/// variable, any other a number ([`Saves`]: a missing file reads as 0 or
/// `""`; system variable 24 reads 1 from a save that loads). The
/// read leaves the running game's own variable 24 alone: Game.exe reads
/// into its per-file save cache. Not modelled:
/// Game.exe's refusal of files outside the game folder (an
/// error message and no store).
fn read_save_command(command: &EventCommand, scope: &mut Scope<'_>, saves: &Saves) -> bool {
    let [dest, file, var, ..] = command.int_args[..] else {
        return false;
    };
    let indirect = command
        .int_args
        .get(3)
        .is_some_and(|flags| flags & READ_SAVE_INDIRECT != 0);
    let var = if indirect { scope.get_int(var) } else { var };
    let (slot, path) = save_target(scope, file);
    if scope.get_string(dest).is_some() {
        scope.set_string(dest, &saves.string(slot, &path, var))
    } else {
        scope.set_int(dest, saves.int(slot, &path, var))
    }
}

/// The save file of a 220 / 221 / 222 `file` argument: a string names the
/// file (slot 0), cleaned ([`save_path`]); otherwise its value is the slot
/// of `Save/SaveData<nn>.sav`.
fn save_target(scope: &Scope<'_>, file: i32) -> (i32, String) {
    match scope.get_string(file) {
        Some(path) => (0, save_path(path)),
        None => (scope.get_int(file), DEFAULT_SAVE_PATH.to_owned()),
    }
}

/// Command 222: `[value, file, var, flags]`,
/// as 221 with the value written instead of read: a string `value` writes
/// its text into string variable `var`, any other its number
/// ([`Saves::set_int`]: only into a save that exists, never a self
/// variable). Not modelled, as for 221: Game.exe's refusal of files
/// outside the game folder.
fn write_save_command(command: &EventCommand, scope: &Scope<'_>, saves: &Saves) -> bool {
    let [value, file, var, ..] = command.int_args[..] else {
        return false;
    };
    let indirect = command
        .int_args
        .get(3)
        .is_some_and(|flags| flags & READ_SAVE_INDIRECT != 0);
    let var = if indirect { scope.get_int(var) } else { var };
    let (slot, path) = save_target(scope, file);
    match scope.get_string(value) {
        Some(text) => saves.set_string(slot, &path, var, &text),
        None => saves.set_int(slot, &path, var, scope.get_int(value)),
    };
    true
}

/// The music a loaded save plays: its BGM list row, else its file at the
/// levels the save held (100 % for an engine save), else none.
fn load_music(data: &SaveData, dbs: &Databases) -> BgmChange {
    let play = |file: String, volume, pitch, pan| BgmChange::Play {
        file,
        volume,
        pitch,
        fade: 0,
        start: 0,
        loop_start: 0,
        pan,
    };
    match data
        .bgm_number
        .and_then(|n| list_entry(dbs, BGM_LIST_TYPE, n))
    {
        Some((file, volume, pitch)) => play(file, volume, pitch, 0),
        None if !data.bgm_file.is_empty() => {
            let levels = data.bgm_levels.unwrap_or(BgmLevels {
                volume: 100,
                pitch: 100,
                pan: 0,
            });
            // A pitch of 0 or less plays at 100 %; the Sample and v3 saves hold 0
            // there while their music plays.
            play(
                data.bgm_file.clone(),
                levels.volume,
                bgm_pitch_percent(levels.pitch),
                levels.pan,
            )
        }
        None => BgmChange::Stop { fade: 0 },
    }
}

/// Puts a loaded save's state into the world: its variables (the
/// read-only system variables the host sets are kept), every common
/// event's self variables, the party, and, from a Game.exe save, the
/// changeable database and the pictures. System variable 24 reads 1, as
/// Game.exe's loader marks the state it read before copying
/// it into the running game, and system variable 25 is the `slot` loaded
/// (a boot common event loads slot 1 until it reads 1 there).
///
/// The save's database replaces the engine's values when its types and
/// fields are the engine's ([`Databases::restore_variable`]); one that
/// disagrees leaves the engine's untouched. The user and system databases
/// are not saved. The save's pictures are the whole table, so the ones
/// shown before the load go, whether or not the save holds any.
#[allow(clippy::too_many_arguments)]
fn restore_save(
    data: SaveData,
    slot: i32,
    vars: &mut VariableStore,
    common_selves: &mut CommonSelves,
    party: &mut Party,
    databases: &mut Databases,
    pictures: &mut Pictures,
    screen_tone: &mut ScreenTone,
) {
    if let Some(cdb) = &data.cdb {
        databases.restore_variable(cdb).ok();
    }
    // A save without a picture table (a tail that does not decode) still
    // drops the pictures shown before the load, the title's and the menu's.
    pictures.replace(data.pictures.iter().flatten().cloned());
    // A save without a tone (an engine save, a layout not decoded) keeps the
    // one showing.
    if let Some(tone) = data.screen_tone {
        *screen_tone = tone;
    }
    let mut loaded = data.variables;
    // Game.exe reads the stream into the running game's objects, so a system variable the save
    // does not hold keeps the value the game has (CE 37's base font size, set once at
    // start-up). The save's own values go over the running ones, then the read-only ones are
    // the host's again.
    let running = std::mem::take(&mut vars.system);
    let mut system = running.clone();
    system.extend(loaded.system.iter().map(|(&n, &value)| (n, value)));
    for (&n, &value) in &running {
        if is_read_only_system(n) {
            system.insert(n, value);
        }
    }
    loaded.system = system;
    loaded.system.insert(SYSTEM_SAVE_READ_CHECK, 1);
    loaded.system.insert(SYSTEM_CURRENT_SAVE, slot);
    *vars = loaded;
    *common_selves = data.common_selves;
    *party = data.party;
}

/// The map events as a Game.exe save lists them: id, position, the graphic
/// shown and the facing, in map order, erased ones too.
fn saved_events(map: &MapInfo) -> Vec<SavedEvent> {
    map.events
        .iter()
        .zip(&map.graphics)
        .enumerate()
        .filter_map(|(i, (character, graphic))| {
            Some(SavedEvent {
                id: i32::try_from(character.event?.id).ok()?,
                position: (character.position.x, character.position.y),
                graphic: graphic.clone(),
                direction: character.direction,
                erased: false,
                live: map.looks.get(i).copied(),
                route_index: None,
            })
        })
        .collect()
}

/// The map's tiles as the state stream holds them.
fn map_tiles(map: &MapInfo) -> Option<MapTiles> {
    let grid = &*map.grid;
    let size = |n: i32| u32::try_from(n).ok();
    MapTiles::from_rows(
        (
            size(grid.size.0)?,
            size(grid.size.1)?,
            u32::try_from(grid.layers).ok()?,
        ),
        &grid.tiles,
    )
}

/// A file name from a string variable, as Game.exe cleans it: the `\`
/// marker `01 02 01` and doubled backslashes become one backslash.
fn save_path(mut path: String) -> String {
    for doubled in ["\u{1}\u{2}\u{1}", "\\\\"] {
        while path.contains(doubled) {
            path = path.replace(doubled, "\\");
        }
    }
    path
}

fn apply_party_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    party: &mut Party,
    character_changes: &mut Vec<CharacterChangeRequest>,
) -> bool {
    let args = &command.int_args;
    let Some(&header) = args.first() else {
        return false;
    };
    // The sprite of operations 1..=3: the literal, or with bit 0x100 the
    // string `int_args[2]` refers to.
    let sprite = || {
        if header & 0x100 == 0 {
            command.str_args.first().map(|s| s.as_str().to_owned())
        } else {
            args.get(2).and_then(|&raw| scope.get_string(raw))
        }
    };
    match (header & 0x0F, (header >> 4) & 0x0F) {
        // Remove (the v2 game).
        (0, _) => args
            .get(1)
            .is_some_and(|&position| party.remove(scope.get_int(position))),
        (1, _) => {
            let Some(&position) = args.get(1) else {
                return false;
            };
            sprite().is_some_and(|file| party.insert(scope.get_int(position), &file))
        }
        // Replace the sprite at a position.
        (2, _) => {
            let Some(&position) = args.get(1) else {
                return false;
            };
            sprite().is_some_and(|file| party.set(scope.get_int(position), &file))
        }
        // Remove the members with a sprite.
        (3, _) => sprite().is_some_and(|file| {
            party.remove_matching(&file);
            true
        }),
        // Synchro on / off: the followers step with the
        // hero. Following on / off: they trail it or stay.
        (4, op @ (3 | 4 | 9 | 10)) => {
            character_changes.push(CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: match op {
                    3 | 4 => CharacterChange::PartySynchro(op == 3),
                    _ => CharacterChange::PartyFollowing(op == 9),
                },
            });
            true
        }
        // Make the party transparent / opaque: the hero's opacity, which the followers are drawn with.
        (4, op @ (5 | 6)) => {
            character_changes.push(CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: CharacterChange::Opacity(if op == 5 { 0 } else { u8::MAX }),
            });
            true
        }
        // Save / load the party's graphics.
        (4, 7) => {
            party.save();
            true
        }
        (4, 8) => {
            party.load();
            true
        }
        (4, 1) => {
            party.erase_all();
            true
        }
        (4, 0) => {
            party.push_to_front();
            true
        }
        // Warp the followers onto the hero (CE 39).
        (4, 2) => {
            character_changes.push(CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: CharacterChange::WarpFollowers,
            });
            true
        }
        _ => false,
    }
}

/// Command 121 flag: the operation covers a range of variables.
const VARIABLE_RANGE_FLAG: i32 = 0x0001_0000;
/// Most extra variables one 121 range covers.
const MAX_VARIABLE_RANGE: i32 = 100_000;

/// Command 150 header bits.
const PICTURE_RELATIVE: i32 = 0x0001_0000;
const PICTURE_RANGE: i32 = 0x0100_0000;
const PICTURE_LINK_TO_SCROLL: i32 = 0x0200_0000;
const PICTURE_FREE_TRANSFORM: i32 = 0x0400_0000;
/// Header bits 20..24 of a show or move: the zoom mode.
const ZOOM_SEPARATE: i32 = 3;
const ZOOM_SAME: i32 = 4;
/// `int_args[12]` bits 24..32: keep the picture's color.
const COLOR_SAME: i32 = 1;
/// `int_args[12]` bits 24..32: explicit colors in `int_args[15..18]`.
const COLORS_GIVEN: i32 = 2;

/// Command 290 on pictures, resolved in `scope`: `None` for the forms not
/// decoded. Confirmed in Game.exe (handler, per-picture setter).
///
/// `[header, duration, first ID, last ID, p1, p2, p3, delay]`, the delay
/// optional; every value resolves
/// as a reference. Header bits 0..4 pick the target (`0` picture; `1`
/// character, `2` map, `3` mask are not decoded), bits 4..12 the effect
/// type in the editor's order:
///
/// - `0` flash and `1` adjust color: `p1..p3` red, green, blue
///   (`-200..=200`, kept as [`PictureEffect::channel`]);
/// - `2` shift position to `(p1, p2)` (final values);
/// - `3` shake by `(p1, p2)` pixels for `p3` half swings, `duration` frames
///   per half swing;
/// - `5` blink A and `6` blink B: color `p1..p3` every `duration` frames;
/// - `7` auto scale: the zoom swells by up to `(p1, p2)` percent points and
///   back over `2 * duration` frames, resting `p3` frames each cycle; counts
///   one per frame, not by the frame step. The marker of CE 40: `[112, 10,
///   1600090, 1600090, 12, 12, 2]`;
/// - `8` auto switch pattern (One), `9` (Loop) and `10` (Round Trip):
///   from pattern `p1` to `p2`, one step every
///   `duration` frames (`p3` unused). The UTF-8 3.x game map 151 event 0: `[128, 2,
///   -1510, -1510, 1, 4, 0]`, `[144, 5, -1520, -1520, 1, 4, 0]`;
/// - `15` and `16` do nothing, `11..=14` and
///   `17..=27` are accepted without being modelled
///   ([`PictureEffect::Extended`]; the UTF-8 3.x game's CE 400 `[224, 0, 1600002,
///   1600002, 255, 0, 0]` is kind 14);
/// - `28` change Z-order to `p1` (Sample Game
///   `SampleMapA` event 20: `[448, 0, 10, 10, 1, 0, 0]`).
///
/// Types above 28 are not decoded.
/// Game.exe's setter divides a duration of 2 or more by its
/// frame skip divisor (1 at full speed) before any type reads it, so every
/// effect here gets the divided duration.
fn effect_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    frame_step: u32,
) -> Option<PictureCommand> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != 0 {
        return None;
    }
    let value = |index: usize| args.get(index).map(|&raw| scope.get_int(raw));
    let ticks = |index: usize| value(index).map_or(0, |n| u32::try_from(n).unwrap_or(0));
    let (first, last) = (value(2)?, value(3)?);
    let (p1, p2, p3) = (value(4)?, value(5)?, value(6)?);
    let raw_duration = ticks(1);
    let duration = if raw_duration >= 2 {
        raw_duration / frame_step.max(1)
    } else {
        raw_duration
    };
    let color = [p1, p2, p3].map(PictureEffect::channel);
    let effect = match (header >> 4) & 0xFF {
        0 => PictureEffect::Flash { color, duration },
        1 => PictureEffect::AdjustColor { color, duration },
        2 => PictureEffect::Shift {
            x: p1,
            y: p2,
            duration,
        },
        3 => PictureEffect::Shake {
            x: p1,
            y: p2,
            times: p3,
            half_period: duration,
        },
        4 => PictureEffect::Zoom {
            x: p1,
            y: p2,
            percent: p3,
            duration,
        },
        kind @ (5 | 6) => PictureEffect::Blink {
            color,
            interval: duration,
            auto_flash: kind == 6,
        },
        7 => PictureEffect::AutoScale {
            x: p1,
            y: p2,
            half_period: duration,
            rest: p3,
        },
        kind @ 8..=10 => PictureEffect::AutoPattern {
            first: p1,
            last: p2,
            interval: duration,
            mode: match kind {
                8 => PatternMode::Once,
                9 => PatternMode::Loop,
                _ => PatternMode::RoundTrip,
            },
        },
        15 | 16 => PictureEffect::NoOp,
        kind @ (11..=14 | 17..=27) => PictureEffect::Extended {
            kind,
            value: p1,
            duration,
        },
        28 => PictureEffect::ZOrder(p1),
        _ => return None,
    };
    Some(PictureCommand {
        ids: (first.min(last), first.max(last)),
        delay: ticks(7),
        action: PictureAction::Effect(effect),
    })
}

/// Header bits 0..4 of command 290: the screen and all pictures.
const EFFECT_TARGET_SCREEN_ALL: i32 = 3;

/// Command 290 on the screen and all pictures (handler, target 3):
/// `None` for other targets, else whether the
/// command resets every picture's effects. Type 0 does, clearing the effect
/// flags of the whole picture table and the screen shaders;
/// the other types are passed over, understood.
fn screen_effect_command(command: &EventCommand) -> Option<bool> {
    let header = *command.int_args.first()?;
    (header & 0x0F == EFFECT_TARGET_SCREEN_ALL).then_some((header >> 4) & 0xFF == 0)
}

/// Header bits 0..4 of command 290: the map.
const EFFECT_TARGET_MAP: i32 = 2;
/// Header bits 4..12 of command 290: the effect type.
const EFFECT_TYPE_MASK: i32 = 0xFF0;

/// Command 290 on the map, resolved in `scope`: `[x, y, percent, frames]`
/// for [`MapZoom::change`], or `None` for other targets. Confirmed in Game.exe
/// (reached from the handler when header bits 0..4
/// are `2`).
///
/// The map has one effect type, `0` (bits 4..12), the zoom; Game.exe does
/// nothing for other types, which are reported here. `[header, frames, _,
/// _, x, y, percent]`, each resolved as a reference: `(x, y)`
/// the screen point the zoom is centered on, `percent` the zoom (100 actual
/// size; below 1 taken as 1), `frames` the duration, passed to
/// the map object's zoom as `(x, y, percent, frames)`.
/// Sample Game `TitleMap` event 0: `[2, 10, 0, 0, 160, 120, 200]`, then
/// `[2, 10, 0, 0, 160, 120, 100]`.
fn map_zoom_command(command: &EventCommand, scope: &Scope<'_>) -> Option<[i32; 4]> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != EFFECT_TARGET_MAP || header & EFFECT_TYPE_MASK != 0 {
        return None;
    }
    let value = |index: usize| args.get(index).map(|&raw| scope.get_int(raw));
    let frames = value(1)?;
    let percent = value(6)?.max(1);
    let (x, y) = (value(4)?, value(5)?);
    Some([x, y, percent, frames])
}

/// Header bits 0..4 of command 290: a character.
const EFFECT_TARGET_CHARACTER: i32 = 1;
/// Character IDs `-7..=-3` name the followers, which are not simulated.
const FOLLOWERS: std::ops::RangeInclusive<i32> = -7..=-3;

/// What a command 290 does to a character.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CharacterCommand {
    Effect(CharacterEffect),
    Change(CharacterChange),
}

/// Command 290 on a character, resolved in `scope` for the event running
/// as `running`: the character and what happens to it, `Some(None)` when
/// nothing does (an ID naming no character, a follower, which the engine
/// does not simulate, or a facing out of range); `None` for other targets
/// and the types not decoded. Confirmed in Game.exe (see
/// [`crate::character_effect`]): reached from the handler when header bits
/// 0..4 are `1`.
///
/// `[header, frames, character, _, p1, p2, p3]`; the character as command
/// 201's ([`route_target`]). Header bits 4..12:
/// - `0` flash, `frames` long, red / green / blue `p1..p3` in
///   `-100..=100`; `1` shake, `frames` per half swing (at
///   least 1), `(p1, p2)` pixels, `p3` half swings; every
///   argument resolved as a reference. Sample Game `SampleMapA` event 14
///   "Effect Lady": `[1, 40, -1, 0, 100, 100, 100]` and `[17, 1, -1, 0, 2,
///   0, 100]`;
/// - `2` Blink A and `3` Blink B: the interval in
///   `frames` (0 turns the blink off) and the colour `p1..p3` in
///   `-100..=100`. The UTF-8 3.x game map 151 event 4: `[33, 5, -2, 0, -40, -40,
///   -35]`, `[49, 0, -2, 0, -30, -30, -25]`;
/// - `7..=16` a [`CharacterChange`] from `p1` (and `p2`). Sample Game CE 39
///   "■Switch Pixel Movement": `[113, 0, -2, 0, C17, C18, 0]` (pixel
///   movement), `[129, 0, -3, 0, 1, 0, 0]` (walking pose on a follower),
///   `[193, 0, -2, 0, 1, 0, 0]` (fixed direction);
/// - `50` the character sheet, `str_args[0]` with its value codes expanded.
///   The UTF-8 3.x game's map 8 event 8: `[801, 0, -2, 0, 0, 0, 0]`;
/// - every other type is accepted and changes nothing: 4..=6, 17..=49,
///   51, 52 (not modelled) and past 52.
fn character_effect_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    running: EventScope,
) -> Option<Option<(RouteTarget, CharacterCommand)>> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != EFFECT_TARGET_CHARACTER {
        return None;
    }
    let value = |index: usize| args.get(index).map(|&raw| scope.get_int(raw));
    let character = value(2)?;
    // `int_args[4]` as it is, clamped to 0..=1 (types 8, 10..=14).
    let flag = || args.get(4).map(|&raw| raw.clamp(0, 1) != 0);
    let level = |index| value(index).map(|v| u8::try_from(v.clamp(0, 6)).unwrap_or(0));
    let effect = match (header & EFFECT_TYPE_MASK) >> 4 {
        0 => CharacterCommand::Effect(CharacterEffect::Flash {
            color: [value(4)?, value(5)?, value(6)?],
            frames: value(1)?,
        }),
        1 => CharacterCommand::Effect(CharacterEffect::Shake {
            x: value(4)?,
            y: value(5)?,
            times: value(6)?,
            half_period: value(1)?,
        }),
        kind @ (2 | 3) => CharacterCommand::Effect(CharacterEffect::Blink {
            color: [value(4)?, value(5)?, value(6)?],
            interval: value(1)?,
            auto_flash: kind == 3,
        }),
        7 => CharacterCommand::Change(CharacterChange::PixelMove {
            x: value(4)?,
            y: value(5)?,
        }),
        8 => CharacterCommand::Change(CharacterChange::WalkingPose(flag()?)),
        9 => {
            let facing = u8::try_from(value(4)?)
                .ok()
                .filter(|&key| key != 5)
                .and_then(Direction::from_numpad);
            // Out of range, Game.exe changes nothing.
            let Some(facing) = facing else {
                return Some(None);
            };
            CharacterCommand::Change(CharacterChange::Facing(facing))
        }
        kind @ 10..=14 => {
            let option = [
                page_options::IDLE_ANIMATION,
                page_options::WALK_ANIMATION,
                page_options::FIXED_DIRECTION,
                page_options::PASS_THROUGH,
                page_options::ABOVE_CHARACTERS,
            ][usize::try_from(kind - 10).ok()?];
            CharacterCommand::Change(CharacterChange::Option {
                option,
                on: flag()?,
            })
        }
        15 => CharacterCommand::Change(CharacterChange::MoveSpeed(level(4)?)),
        16 => CharacterCommand::Change(CharacterChange::MoveFrequency(level(4)?)),
        50 => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            let name = expand_values(raw, |name, arg| scope.value(name, arg));
            CharacterCommand::Change(CharacterChange::Graphic(name))
        }
        _ => CharacterCommand::Change(CharacterChange::NoOp),
    };
    if FOLLOWERS.contains(&character) {
        return Some(None);
    }
    Some(route_target(character, running).map(|target| (target, effect)))
}

/// What a command 280 does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShakeCommand {
    /// Modes 0 (vertical) and 1 (horizontal): [`ScreenShake::start`].
    Start {
        horizontal: bool,
        strength: i32,
        speed: i32,
        frames: i32,
    },
    /// Mode 2: [`ScreenShake::stop`].
    Stop,
}

/// Header bits 8..12 of command 280: the mode.
const SHAKE_VERTICAL: i32 = 0;
const SHAKE_HORIZONTAL: i32 = 1;
const SHAKE_STOP: i32 = 2;

/// Command 280 "Shake Screen", resolved in `scope`: `None` for modes 3 and
/// up, which Game.exe does nothing for. Confirmed in Game.exe:
/// `[header, frames]`; header bits 0..4 the strength (editor
/// "Power 1..7" = 0..6), bits 4..8 the speed ("Speed 1 (Slow)..7 (Fast)" =
/// 0..6), bits 8..12 the mode ("Vert. Shake; Horz. Shake; Stop Shake").
/// Only the start reads `frames`, resolved as a reference.
/// Sample Game `SampleMapA` event 14 "Effect Lady" line 16: `[68, 30]`, a
/// vertical shake of strength 4 and speed 4 for 30 frames.
fn screen_shake_command(command: &EventCommand, scope: &Scope<'_>) -> Option<ShakeCommand> {
    let header = *command.int_args.first()?;
    let mode = (header >> 8) & 0x0F;
    match mode {
        SHAKE_VERTICAL | SHAKE_HORIZONTAL => Some(ShakeCommand::Start {
            horizontal: mode == SHAKE_HORIZONTAL,
            strength: header & 0x0F,
            speed: (header >> 4) & 0x0F,
            frames: scope.get_int(*command.int_args.get(1)?),
        }),
        SHAKE_STOP => Some(ShakeCommand::Stop),
        _ => None,
    }
}

/// A picture's file name without the line end (and blanks) a name typed on
/// Windows can end in; the file is the same one.
fn picture_file(mut name: String) -> String {
    name.truncate(name.trim_end_matches(['\r', '\n', ' ']).len());
    name
}

/// Command 150, resolved in `scope`: `None` for the forms not decoded.
///
/// Header (`int_args[0]`): bits 0..4 the operation (`0` show, `1` move, `2`
/// erase, `3` reset delay), bits 4..8 the show type (`0` file in
/// `str_args[0]`, `1` file named by string variable `int_args[11]`, `2` text,
/// `3` window from the file in `str_args[0]`, `4` window from string
/// variable `int_args[11]`), bits 8..12 the blend mode (`0xF` same), bits
/// 12..16 the anchor ([`Anchor::from_code`]), bit 16 relative position, bits
/// 20..24 the zoom mode (`3` separate width and height, `4` same), bit 24 a
/// range of IDs, bit 25 linked to the map scroll, bit 26 free transform.
///
/// Show and move: `[header, id, ticks, divisions or window width, divisions
/// or window height, pattern, opacity, x, y, zoom, angle, string variable,
/// color flags, delay, last ID, red, green, blue, zoom height, x2, y2, x3,
/// y3, x4, y4]`, trailing arguments optional. Every value resolves as a
/// reference; `-1000000` keeps the current value. Erase: `[header, id,
/// ticks, delay, _, last ID]`. Reset delay: `[header, id, last ID]`.
///
/// Free transform (Game.exe show and move): the
/// corners are top-left `[7, 8]`, top-right `[19, 20]`, bottom-left `[21,
/// 22]`, bottom-right `[23, 24]`, taken as they are (no "same"); zoom and
/// angle stay. Only file shows test the bit; a move carries the corners
/// and [`crate::picture::Pictures`] applies them to file pictures only.
///
/// A move keeps the anchor (provisional: the Sample Game's moves carry anchor
/// 0 on pictures shown centered). Pictures never make the event wait.
fn picture_command(command: &EventCommand, scope: &Scope<'_>) -> Option<PictureCommand> {
    let args = &command.int_args;
    let header = *args.first()?;
    let arg = |i: usize| args.get(i).map(|&raw| scope.get_int(raw));
    let keep = |i: usize| arg(i).filter(|&value| value != SAME);
    let ticks = |i: usize| keep(i).map_or(0, |t| u32::try_from(t).unwrap_or(0));
    let id = arg(1)?;
    let range = header & PICTURE_RANGE != 0;
    let last = |i: usize| if range { keep(i).unwrap_or(id) } else { id };
    let (ids, delay, action) = match header & 0x0F {
        op @ (0 | 1) => {
            let show_type = (header >> 4) & 0x0F;
            let file_type = op == 0 && matches!(show_type, 0 | 1);
            let free_transform = if header & PICTURE_FREE_TRANSFORM != 0 && (op == 1 || file_type) {
                let corner = |x: usize, y: usize| Some((arg(x)?, arg(y)?));
                Some([
                    corner(7, 8)?,
                    corner(19, 20)?,
                    corner(21, 22)?,
                    corner(23, 24)?,
                ])
            } else {
                None
            };
            let zoom = keep(9).filter(|_| free_transform.is_none());
            let (zoom_width, zoom_height) = match (header >> 20) & 0x0F {
                _ if free_transform.is_some() => (None, None),
                ZOOM_SAME => (None, None),
                ZOOM_SEPARATE => (zoom, keep(18)),
                _ => (zoom, zoom),
            };
            let percent = |i: usize| keep(i).unwrap_or(crate::picture::FULL_PERCENT);
            // Without color flags the color is white again: only `COLOR_SAME` keeps the picture's.
            let color = match args.get(12).map(|flags| flags >> 24) {
                Some(COLOR_SAME) => None,
                Some(COLORS_GIVEN) => Some([percent(15), percent(16), percent(17)]),
                _ => Some([crate::picture::FULL_PERCENT; 3]),
            };
            let size = |i: usize| keep(i).map(|n| u32::try_from(n.max(1)).unwrap_or(1));
            let change = PictureChange {
                anchor: (op == 0)
                    .then(|| Anchor::from_code((header >> 12) & 0x0F))
                    .map(|anchor| anchor.ok_or(()))
                    .transpose()
                    .ok()?,
                blend: BlendMode::from_code((header >> 8) & 0x0F),
                divisions: file_type.then(|| size(3).zip(size(4))).flatten(),
                pattern: keep(5),
                opacity: keep(6),
                x: keep(7),
                y: keep(8),
                relative: header & PICTURE_RELATIVE != 0,
                zoom_width,
                zoom_height,
                angle: keep(10).filter(|_| free_transform.is_none()),
                color,
                free_transform,
                link_to_scroll: header & PICTURE_LINK_TO_SCROLL != 0,
                duration: ticks(2),
            };
            let action = if op == 1 {
                PictureAction::Move(change)
            } else {
                let raw = command.str_args.first().map_or("", |s| s.as_str());
                // A name read from a string variable is a template: its
                // codes, nested ones included, expand when the picture is
                // shown (the UTF-8 3.x game's name tag frame).
                let named = || {
                    let name = scope.get_string(*args.get(11)?)?;
                    Some(scope.expanded(&name).plain())
                };
                let window = |file: String| PictureSource::Window {
                    file: picture_file(file),
                    width: keep(3).unwrap_or(0),
                    height: keep(4).unwrap_or(0),
                };
                let source = match show_type {
                    0 => PictureSource::File(picture_file(scope.expanded(raw).plain())),
                    1 => PictureSource::File(picture_file(named()?)),
                    2 => PictureSource::Text(scope.expanded(raw)),
                    3 => window(scope.expanded(raw).plain()),
                    4 => window(named()?),
                    _ => return None,
                };
                PictureAction::Show { source, change }
            };
            ((id, last(14)), ticks(13), action)
        }
        2 => (
            (id, last(5)),
            ticks(3),
            PictureAction::Erase { duration: ticks(2) },
        ),
        3 => ((id, last(2)), 0, PictureAction::ResetDelay),
        _ => return None,
    };
    Some(PictureCommand { ids, delay, action })
}

/// The reference of system variable 0, which `9_000_000 + n` addresses.
const SYSTEM_VARIABLE_REF: i32 = 9_000_000;

/// What command 124 reads from besides variables.
struct InfoSources<'a> {
    map: &'a MapInfo,
    /// The map event whose scope the command runs in (Game.exe's
    /// interpreter; `None` for a common event a trigger started).
    this_event: Option<u32>,
    /// The common event the command is in.
    common_event: Option<u32>,
    playing_bgm: Option<i32>,
    pictures: &'a Pictures,
    metrics: Option<&'a dyn PictureMetrics>,
    /// The camera, tile size and zoom the screen conversions read.
    screen: ScreenSpace,
    /// The pointer as the frame's input holds it.
    mouse: MouseState,
}

/// Command 124 header bits other than the source (bits 12..16) and the
/// assignment (bits 8..12).
mod info_flags {
    /// Limit the result to ±999,999.
    pub const CLAMP: i32 = 0x01;
    /// Store into the variable whose reference `dest` holds.
    pub const DEST_INDIRECT: i32 = 0x10;
    /// Coordinates are in half tiles.
    pub const HALF_UNIT: i32 = 0x20;
    /// What the map coordinate source reads, bits 16..24: Game.exe's handler
    /// reads `(header >> 16) & 0xFF`, valid 0..=30 and 150..=162
    pub const SUB_MODE_MASK: i32 = 0x00FF_0000;
    /// Set by games' reads of the map ID and size (`0x3040`) and of
    /// characters (`124 [1600012, 12352, 26]`); Game.exe's handler has no
    /// check on the header's other bits and sources 1..3 never read it, so
    /// it is accepted everywhere.
    pub const UNTRACED_BIT_40: i32 = 0x40;
    /// Every bit Game.exe reads.
    pub const KNOWN: i32 = 0x00FF_FF31 | UNTRACED_BIT_40;
}

/// An indirect 124 destination below the references names `V[n]`.
const NORMAL_VARIABLE_BASE: i32 = 2_000_000;

/// Command 124, `[dest, header, ..]`, confirmed in Game.exe. Bits 12..16 of the header pick what is read ([`info_value`]);
/// bits 8..12 apply it to `dest` with [`assign_variable`] (Game.exe's table
/// has the same nine operators as 121's, saturating, dividing by
/// 1 for 0); `0x01` limits the result to ±999,999; `0x10` makes `dest` hold
/// the reference to write (a value below 1,000,000 is `V[n]`). CE 63 halves
/// a picture's size with `/=` (header `0x4400`).
///
/// Sources other than 1..4 write nothing. Skipped (false):
/// other header bits, and what [`info_value`] does not answer.
fn apply_info_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &InfoSources<'_>,
) -> bool {
    let Some((&[dest, header], rest)) = command.int_args.split_first_chunk::<2>() else {
        return false;
    };
    let source = (header >> 12) & 0x0F;
    if header & !info_flags::KNOWN != 0 {
        return false;
    }
    // Sources 0 and 5..15 leave the handler without a write.
    if !(1..=4).contains(&source) {
        return true;
    }
    let Some(value) = info_value(header, rest, scope, sources) else {
        return false;
    };
    let target = if header & info_flags::DEST_INDIRECT != 0 {
        let reference = scope.get_int(dest);
        if reference < FIRST_REFERENCE {
            reference.saturating_add(NORMAL_VARIABLE_BASE)
        } else {
            reference
        }
    } else {
        dest
    };
    let Some(mut result) = assign_variable((header >> 8) & 0x0F, scope.get_int(target), value)
    else {
        return false;
    };
    if header & info_flags::CLAMP != 0 {
        result = result.clamp(-VARIABLE_CLAMP_LIMIT, VARIABLE_CLAMP_LIMIT);
    }
    scope.set_int(target, result);
    true
}

/// The value command 124 reads for the source in `header` (bits 12..16,
/// Game.exe table) from arguments `args` (those after the
/// header; the field is read as is):
///
/// - `1` character `[char, field]`: `char` is read as a
///   reference twice (by the handler, then by the lookup), see
///   [`MapInfo::character`]; no such character reads -1, else
///   [`MapInfo::character_field`];
/// - `3` system information `[field]` (table): `0`
///   "Current Map ID", `1` "Playing BGM Number (Only BGM
///   Selected from `SysDB`)" (the list row playing or -1), `14`
///   "This Map Event ID (In Common, Caller's ID)" (the interpreter's, -1 outside a map event's scope), `15` / `16` the map's width
///   / height, `17` "This Common Event ID" (-1 outside a common
///   event); fields above 35 (and below 0) read 0;
/// - `2` map coordinates `[x, y]`, both read as references, halved when
///   the header has [`info_flags::HALF_UNIT`]; the
///   sub-mode in bits 16..24 (table): `0` the terrain tag, `1`
///   the ID of the map event on the tile (-1 for none), `2` the passability
///   of the tiles alone and `3` of the tiles and the solid map events
///   (0 open, 1 blocked), `4` the ID of the top chip (the highest layer's
///   that is not 0), `5..=7` the chip ID of layer 0..2, `8..=10` the tag of
///   layer 0..2. The screen
///   conversions of [`SubMode`] (`0x16` / `0x17` tile to screen, `0x98..=0x9b`,
///   `0xa1`, `0xa2` screen point to tile, half tile and world pixel) read
///   the camera and zoom ([`ScreenSpace`]). A tile ID off the map or its
///   layers, and the other sub-modes, read nothing;
/// - `4` picture `[id, field]`, the ID read as a reference: [`picture_info`].
///
/// `None` for the fields that need state the core does not keep (BGS, sound positions and
/// lengths, the mouse, the main event's ID and line, memory).
fn info_value(
    header: i32,
    args: &[i32],
    scope: &Scope<'_>,
    sources: &InfoSources<'_>,
) -> Option<i32> {
    let map = sources.map;
    match ((header >> 12) & 0x0F, args) {
        (1, &[character, field, ..]) => {
            let id = scope.get_int(scope.get_int(character));
            match map.character(id, sources.this_event) {
                CharacterLookup::Found(found) => map.character_field(found, field),
                CharacterLookup::Missing => Some(-1),
                // The followers are not kept on the map: they read as absent.
                CharacterLookup::Follower => Some(-1),
            }
        }
        (3, &[field, ..]) => {
            let or_none = |id: Option<u32>| id.map_or(Some(-1), |id| i32::try_from(id).ok());
            match field {
                system_field::MAP_ID => i32::try_from(map.map_id).ok(),
                system_field::PLAYING_BGM => Some(sources.playing_bgm.unwrap_or(-1)),
                // No sound is played in the engine's headless runs, nor is a
                // position or length known (Game.exe leaves 0 when nothing
                // plays).
                system_field::PLAYING_BGS => Some(-1),
                system_field::BGM_POSITION
                | system_field::BGS_POSITION
                | system_field::BGM_LENGTH
                | system_field::BGS_LENGTH => Some(0),
                system_field::THIS_EVENT => or_none(sources.this_event),
                system_field::MAP_WIDTH => Some(map.size.0),
                system_field::MAP_HEIGHT => Some(map.size.1),
                system_field::THIS_COMMON_EVENT => or_none(sources.common_event),
                system_field::MOUSE_LEFT => Some(i32::from(sources.mouse.left)),
                system_field::MOUSE_RIGHT => Some(i32::from(sources.mouse.right)),
                system_field::MOUSE_MIDDLE => Some(i32::from(sources.mouse.middle)),
                system_field::MOUSE_WHEEL => Some(sources.mouse.wheel),
                system_field::MOUSE_DX => Some(sources.mouse.dx),
                system_field::MOUSE_DY => Some(sources.mouse.dy),
                system_field::MOUSE_EVENT => Some(event_under_mouse(sources)),
                system_field::MOUSE_X => Some(mouse_in_screen(
                    sources.mouse.x,
                    scope.get_int(SYSTEM_VARIABLE_REF + SYSTEM_SCREEN_WIDTH.cast_signed()),
                )),
                system_field::MOUSE_Y => Some(mouse_in_screen(
                    sources.mouse.y,
                    scope.get_int(SYSTEM_VARIABLE_REF + SYSTEM_SCREEN_HEIGHT.cast_signed()),
                )),
                system_field::MOUSE_INSIDE => Some(i32::from(sources.mouse.inside)),
                // The other cases of the table (0..=35) and the
                // fields past it read 0.
                _ => Some(0),
            }
        }
        (2, &[raw_x, raw_y, ..]) => {
            let (mut x, mut y) = (scope.get_int(raw_x), scope.get_int(raw_y));
            let sub_mode = (header & info_flags::SUB_MODE_MASK) >> 16;
            // The screen conversions (spec section 6): the
            // half-tile flag only changes the units of the tile-to-screen
            // pair, and the screen-point reads ignore it.
            if let Some(mode) = SubMode::from_code(sub_mode) {
                return match mode {
                    SubMode::TileToScreenX | SubMode::TileToScreenY => {
                        let half = header & info_flags::HALF_UNIT != 0;
                        let (sx, sy) = sources.screen.tile_to_screen(half, x, y);
                        Some(if mode == SubMode::TileToScreenX {
                            sx
                        } else {
                            sy
                        })
                    }
                    _ => sources.screen.read_screen_point(mode, x, y),
                };
            }
            if header & info_flags::HALF_UNIT != 0 {
                (x, y) = (x.div_euclid(2), y.div_euclid(2));
            }
            match sub_mode {
                0 => Some(map.terrain_tag(x, y)),
                1 => Some(
                    map.event_at(x, y)
                        .map_or(-1, |id| i32::try_from(id).unwrap_or(-1)),
                ),
                2 => Some(i32::from(!map.is_raw_tile_passable(x, y))),
                3 => Some(i32::from(!map.is_tile_passable(x, y))),
                // A tile off the map reads 0 like the terrain tag: Game.exe's
                // range check of the coordinates logs and does not stop the
                // command (provisional: what it then writes is not confirmed).
                4 => Some(map.top_tile_id(x, y).unwrap_or(0)),
                layer @ 5..=7 => {
                    let layer = usize::try_from(layer - 5).ok()?;
                    (layer < map.grid.layers).then(|| map.tile_id(x, y, layer).unwrap_or(0))
                }
                layer @ 8..=10 => {
                    let layer = usize::try_from(layer - 8).ok()?;
                    (layer < map.grid.layers).then(|| map.tile_tag_layer(x, y, layer).unwrap_or(0))
                }
                _ => None,
            }
        }
        (4, &[id, field, ..]) => picture_info(
            sources.pictures.get(scope.get_int(id)),
            field,
            sources.metrics,
            (
                scope.get_int(SYSTEM_VARIABLE_REF + SYSTEM_MOUSE_X.cast_signed()),
                scope.get_int(SYSTEM_VARIABLE_REF + SYSTEM_MOUSE_Y.cast_signed()),
            ),
        ),
        _ => None,
    }
}

/// Whether command 124 `command` reads the pointer (system information
/// fields 7..=13, 20, 21 and 29): the game then handles the mouse itself.
fn reads_mouse_info(command: &EventCommand) -> bool {
    use system_field as f;
    let source = command.int_args.get(1).map(|header| (header >> 12) & 0x0F);
    let field = command.int_args.get(2).copied();
    source == Some(3)
        && field.is_some_and(|field| {
            (f::MOUSE_LEFT..=f::MOUSE_EVENT).contains(&field)
                || [f::MOUSE_X, f::MOUSE_Y, f::MOUSE_INSIDE].contains(&field)
        })
}

/// The ID of the map event on the tile under the pointer, 0 for the hero when no
/// event stands there, -1 for no one (the pointer off the map included).
///
/// Provisional: the event is looked for before the hero, on the tile the
/// screen point lands on ([`ScreenSpace`], so the camera and zoom count).
fn event_under_mouse(sources: &InfoSources<'_>) -> i32 {
    let (x, y) = (sources.mouse.x, sources.mouse.y);
    let tile = |mode| sources.screen.read_screen_point(mode, x, y);
    let (Some(tile_x), Some(tile_y)) = (tile(SubMode::TileX), tile(SubMode::TileY)) else {
        return -1;
    };
    if let Some(id) = sources.map.event_at(tile_x, tile_y) {
        return i32::try_from(id).unwrap_or(-1);
    }
    let hero = sources.map.hero.position;
    if (hero.x.div_euclid(2), hero.y.div_euclid(2)) == (tile_x, tile_y) {
        0
    } else {
        -1
    }
}

/// `position` held to `0..size` pixels (`size` unknown, 0 or less: as it is).
fn mouse_in_screen(position: i32, size: i32) -> i32 {
    if size > 0 {
        position.clamp(0, size - 1)
    } else {
        position
    }
}

/// Command 124 system information fields, in the editor's order ("Current
/// Map ID; Playing BGM Number; Playing BGS Number; BGM Playback Position;
/// BGS Playback Position; Current BGM Length; Current BGS Length; Mouse
/// Left / Right / Middle Click; Mouse Wheel / X / Y Delta; Event ID at Mouse
/// Position; This Map Event ID; Map Width; Map Height; This Common Event
/// ID; Active Event ID; Active Event Line; ...").
mod system_field {
    pub const MAP_ID: i32 = 0;
    pub const PLAYING_BGM: i32 = 1;
    pub const PLAYING_BGS: i32 = 2;
    pub const BGM_POSITION: i32 = 3;
    pub const BGS_POSITION: i32 = 4;
    pub const BGM_LENGTH: i32 = 5;
    pub const BGS_LENGTH: i32 = 6;
    /// The buttons held (1) or not (0).
    pub const MOUSE_LEFT: i32 = 7;
    pub const MOUSE_RIGHT: i32 = 8;
    pub const MOUSE_MIDDLE: i32 = 9;
    /// The wheel notches this frame, positive up.
    pub const MOUSE_WHEEL: i32 = 10;
    /// How far the pointer moved this frame.
    pub const MOUSE_DX: i32 = 11;
    pub const MOUSE_DY: i32 = 12;
    /// The ID of the map event under the pointer.
    pub const MOUSE_EVENT: i32 = 13;
    pub const THIS_EVENT: i32 = 14;
    pub const MAP_WIDTH: i32 = 15;
    pub const MAP_HEIGHT: i32 = 16;
    pub const THIS_COMMON_EVENT: i32 = 17;
    /// The pointer's position in the game's pixels.
    pub const MOUSE_X: i32 = 20;
    pub const MOUSE_Y: i32 = 21;
    /// 1 while the pointer is over the game's window.
    pub const MOUSE_INSIDE: i32 = 29;
}

/// Command 130's arguments: target, x, y, map ID, flags. Checked on the
/// Sample Game's hero transfers, each of which lands next to the destination
/// map's way back (for example `[-1, 12, 24, 2, 16]` into `SampleMapB`, whose
/// "Transfer to A" sits at (11, 26)). `int_args[5]`, when present, is the
/// facing (resolved, kept when it is not 1..=9 or is 5).
///
/// Game.exe's handler:
/// - target `-1` is the hero; `-10001` the hero, to the row `int_args[1]`
///   (resolved) of `SysDataBase` type 7, whose fields 0, 1 and 2 are the
///   map ID, x and y, each resolved as a reference, the coordinates in
///   tiles; `-2` the running map event; any other
///   value is resolved: `-2` then is the hero on the current map, at
///   or below `-1000` no one (the command does nothing), and from 0 up a
///   map event ID (a request for the runner; the map argument is ignored);
/// - x, y and the map ID are resolved; a map ID of `-1` is the current map;
/// - x and y are doubled into half tiles unless flags bit 0 says they are
///   half tiles already (`2 - (flags & 1)`).
///
/// `None` for a missing argument, map or position-list cell, which skips
/// the command.
fn transfer_signal(
    command: &EventCommand,
    scope: &Scope<'_>,
    databases: &Databases,
    current_map: u32,
) -> Option<Transfer> {
    let [raw_target, raw_x, raw_y, raw_map, ..] = command.int_args[..] else {
        return None;
    };
    let flags = command.int_args.get(4).copied().unwrap_or(0);
    let direction = command
        .int_args
        .get(5)
        .and_then(|&raw| u8::try_from(scope.get_int(raw)).ok())
        .filter(|&d| (1..=9).contains(&d) && d != 5);
    let half = |raw: i32, unit: i32| scope.get_int(raw).wrapping_mul(unit);
    let unit = if flags & TRANSFER_HALF_TILES != 0 {
        1
    } else {
        2
    };
    let map = |raw: i32| match scope.get_int(raw) {
        TRANSFER_CURRENT_MAP => Some(current_map),
        id => u32::try_from(id).ok(),
    };
    // A map event moves on the map shown: the map argument is ignored.
    let event_move = |event_id: u32| {
        Some(Transfer::Event(EventTransferRequest {
            event_id,
            x: half(raw_x, unit),
            y: half(raw_y, unit),
        }))
    };
    let (target, map_id, x, y) = match raw_target {
        TRANSFER_TARGET_POSITION_LIST => {
            let row = scope.get_int(raw_x);
            let field = |field_index| {
                let address = DbAddress {
                    type_name: None,
                    type_index: POSITION_LIST_TYPE,
                    data_name: None,
                    data_index: row,
                    field_name: None,
                    field_index,
                };
                match databases.get(DbKind::System, &address)? {
                    DbCell::Int(value) => Some(scope.get_int(value)),
                    DbCell::Str(_) => None,
                }
            };
            let map_id = u32::try_from(field(0)?).ok()?;
            let (x, y) = (field(1)?.wrapping_mul(2), field(2)?.wrapping_mul(2));
            (TRANSFER_TARGET_HERO, map_id, x, y)
        }
        TRANSFER_TARGET_HERO => (
            TRANSFER_TARGET_HERO,
            map(raw_map)?,
            half(raw_x, unit),
            half(raw_y, unit),
        ),
        TRANSFER_TARGET_THIS_EVENT => {
            return match scope.event.event_id {
                NO_MAP_EVENT => Some(Transfer::Nobody),
                running => event_move(running),
            };
        }
        _ => match scope.get_int(raw_target) {
            TRANSFER_RESOLVED_HERO => (
                TRANSFER_TARGET_HERO,
                current_map,
                half(raw_x, unit),
                half(raw_y, unit),
            ),
            target if target <= TRANSFER_NO_TARGET => return Some(Transfer::Nobody),
            target => {
                return match u32::try_from(target) {
                    Ok(event_id) => event_move(event_id),
                    Err(_) => Some(Transfer::Nobody),
                };
            }
        },
    };
    Some(Transfer::Move(InterpreterSignal::MapTransfer {
        target,
        map_id,
        x,
        y,
        flags,
        direction,
    }))
}

/// A decoded command 130.
enum Transfer {
    /// Someone moves: the host carries it out.
    Move(InterpreterSignal),
    /// A map event moves on the current map, with no wait.
    Event(EventTransferRequest),
    /// The target names no one: nothing happens and the event goes on.
    Nobody,
}

/// Command 130's transition: mode `(int_args[4] >> 4)
/// & 15` 1 copies the screen and fades it out over the new map, 2 fades
/// out to the cleared screen first, holding the events
/// ([`ScreenTransition::start_map_transfer`] `wait`); 0 and the others
/// change maps at once.
fn transfer_transition(command: &EventCommand) -> Option<bool> {
    match (command.int_args.get(4)? >> 4) & 0x0F {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::BgmChange;
    use crate::screen::ScreenTone;
    use crate::test_support::{command, message, move_route, test_common_event, test_database};
    use pretty_assertions::assert_eq;
    use wolf_parsers::WolfString;

    const SCOPE: EventScope = EventScope {
        map_id: 1,
        event_id: 7,
    };
    const NONE: ControlInput = ControlInput::NONE;
    const CANCEL: ControlInput = ControlInput::press(InputSnapshot {
        cancel: true,
        ..InputSnapshot::NONE
    });
    const DOWN: ControlInput = ControlInput::press(InputSnapshot {
        down: true,
        ..InputSnapshot::NONE
    });
    const UP: ControlInput = ControlInput::press(InputSnapshot {
        up: true,
        ..InputSnapshot::NONE
    });

    /// `command` at branch depth `depth`.
    fn at(depth: u8, mut command: EventCommand) -> EventCommand {
        command.branch_depth = depth;
        command
    }

    fn choices(header: i32, options: &[&str]) -> EventCommand {
        EventCommand {
            str_args: options.iter().map(|o| WolfString::new(*o)).collect(),
            ..command(OPCODE_CHOICES, &[header])
        }
    }

    fn shown(text: &str) -> Option<InterpreterSignal> {
        Some(InterpreterSignal::ShowMessage(text.to_owned()))
    }

    /// Starts `commands` and returns the interpreter and a fresh store.
    fn run(commands: &[EventCommand]) -> (EventInterpreter, EventWorld) {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        (interpreter, EventWorld::default())
    }

    /// Resumes until the event completes, confirming every message, and
    /// returns the messages shown.
    fn messages(interpreter: &mut EventInterpreter, vars: &mut EventWorld) -> Vec<String> {
        let mut shown = Vec::new();
        let mut input = NONE;
        for _ in 0..1_000 {
            match interpreter.resume(input, vars) {
                Some(InterpreterSignal::ShowMessage(text)) => shown.push(text),
                Some(InterpreterSignal::Completed) | None => return shown,
                Some(other) => panic!("unexpected {other:?}"),
            }
            input = ControlInput::CONFIRM;
        }
        panic!("event did not finish: {shown:?}")
    }

    /// Runs `commands` with `vars` and returns the messages shown.
    fn messages_with(commands: &[EventCommand], mut vars: EventWorld) -> Vec<String> {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        messages(&mut interpreter, &mut vars)
    }

    #[test]
    fn idle_interpreter_does_nothing() {
        let mut interpreter = EventInterpreter::new();
        let mut vars = EventWorld::default();
        assert!(!interpreter.is_running());
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut vars), None);
        assert_eq!(
            (interpreter.message(), interpreter.event_id()),
            (None, None)
        );
        assert!(interpreter.choices().is_none());
    }

    #[test]
    fn messages_block_until_confirm() {
        let (mut interpreter, mut vars) = run(&[message("@3\nYuichi\n  Hi!"), message("Bye")]);
        assert_eq!(
            (interpreter.is_running(), interpreter.scope()),
            (true, Some(SCOPE))
        );
        assert_eq!(interpreter.message(), None, "nothing runs before resume");
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("Yuichi\n  Hi!"));
        for input in [NONE, CANCEL, DOWN] {
            assert_eq!(interpreter.resume(input, &mut vars), None, "still waiting");
        }
        assert_eq!(interpreter.message(), Some("Yuichi\n  Hi!"));
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("Bye")
        );
        let done = interpreter.resume(ControlInput::CONFIRM, &mut vars);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        assert!(!interpreter.is_running());
    }

    #[test]
    fn message_sounds_play_as_the_window_reaches_them() {
        // The window's frame plays a `\se` once its draw reaches it.
        let (mut interpreter, mut vars) = run(&[message("Hi\\se[SE/Bell.ogg]!")]);
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("Hi!"));
        assert!(interpreter.take_sounds().is_empty(), "nothing drawn yet");
        assert!(!interpreter.answer_prompt(NONE, &vars));
        let sounds = interpreter.take_sounds();
        assert_eq!(
            sounds.iter().map(|s| s.file.as_str()).collect::<Vec<_>>(),
            ["SE/Bell.ogg"]
        );
        assert!(!interpreter.answer_prompt(NONE, &vars));
        assert!(interpreter.take_sounds().is_empty(), "once");
    }

    #[test]
    fn a_message_is_written_to_system_string_25() {
        let (mut interpreter, mut vars) = run(&[message("First"), message("Second")]);
        assert_eq!(vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT), "");
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("First"));
        assert_eq!(
            vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
            "First"
        );
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("Second")
        );
        assert_eq!(
            vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
            "Second"
        );
    }

    #[test]
    fn messages_take_the_ruby_size_as_they_open() {
        // System variable 23 as the window opens,
        // negatives as 0; 0 until an event sets it.
        let ruby_size = |set: Option<i32>| {
            let (mut interpreter, mut vars) = run(&[message("\\r[a,b]")]);
            if let Some(value) = set {
                vars.variables.set_int(SCOPE, 9_000_023, value);
            }
            interpreter.resume(NONE, &mut vars);
            let size = interpreter.shown_message().map(|m| m.lines.ruby_size);
            vars.variables.set_int(SCOPE, 9_000_023, 40);
            assert_eq!(
                interpreter.shown_message().map(|m| m.lines.ruby_size),
                size,
                "kept while open"
            );
            size
        };
        assert_eq!(ruby_size(None), Some(0));
        assert_eq!(ruby_size(Some(12)), Some(12));
        assert_eq!(ruby_size(Some(-3)), Some(0));
    }

    #[test]
    fn messages_substitute_variables() {
        // Sample Game "Edy": "...already at\nLevel \self[1]."
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_001, 12);
        vars.variables.set_int(SCOPE, 2_000_003, -5);
        vars.variables.set_string(3_000_000, "Wolfarl");
        let text = message("\\s[0] is at Level \\self[1]. V3=\\v[3], \\self[9]");
        assert_eq!(
            messages_with(&[text], vars),
            ["Wolfarl is at Level 12. V3=-5, 0"]
        );
    }

    #[test]
    fn a_face_prefix_is_stripped_and_written_to_system_variable_0() {
        // The v2 game: every line starts `@<face>\n`.
        let shown_with_face = |raw: &str| {
            let mut vars = EventWorld::default();
            vars.variables.set_int(SCOPE, 9_000_000, 7);
            let mut interpreter = EventInterpreter::new();
            interpreter.start(SCOPE, &[message(raw)]);
            let texts = messages(&mut interpreter, &mut vars);
            (texts, vars.variables.get_int(SCOPE, 9_000_000))
        };
        assert_eq!(
            shown_with_face("@34\nHello"),
            (vec!["Hello".to_owned()], 34)
        );
        assert_eq!(shown_with_face("@0\r\nA\nB"), (vec!["A\nB".to_owned()], 0));
        assert_eq!(
            shown_with_face("@999999999\nx"),
            (vec!["x".to_owned()], 999_999_999)
        );
        // Not a prefix: left in the text, system variable 0 untouched.
        for raw in ["@\nHi", "@x\nHi", "@12 \nHi", "@1234567890\nHi", "Hi\n@5\n"] {
            assert_eq!(shown_with_face(raw), (vec![raw.to_owned()], 7), "{raw:?}");
        }
    }

    #[test]
    fn extracts_transfer_arguments() {
        // Sample Game, SampleMapA "Dungeon Door": mode 2, with the fade.
        let (mut interpreter, mut vars) =
            run(&[command(130, &[-1, 7, 27, 3, 32]), message("after")]);
        vars.transition.frames = 2;
        assert_eq!(
            interpreter.resume(NONE, &mut vars),
            Some(InterpreterSignal::MapTransfer {
                target: TRANSFER_TARGET_HERO,
                map_id: 3,
                x: 14,
                y: 54,
                flags: 32,
                direction: None,
            })
        );
        assert!(vars.screen_transition.is_running());
        assert!(vars.screen_transition.holds_events(&vars.transition));
        assert!(interpreter.is_running());
        // The first run holds the event; the second does not.
        vars.screen_transition.tick();
        assert_eq!(interpreter.resume(NONE, &mut vars), None);
        vars.screen_transition.tick();
        vars.screen_transition.tick();
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("after"));
    }

    #[test]
    fn transfers_set_the_facing_and_wait_for_a_drawing_transition() {
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_000, 8);
        vars.transition.frames = 2;
        let commands = [
            // Mode 1, facing up from V0.
            command(130, &[-1, 1, 2, 4, 16, 2_000_000]),
            // Facing 5 and 0 keep it.
            command(130, &[-1, 1, 2, 4, 0, 5]),
            command(130, &[-1, 1, 2, 4, 0, 0]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        let direction = |signal: Option<InterpreterSignal>| match signal {
            Some(InterpreterSignal::MapTransfer { direction, .. }) => Some(direction),
            _ => None,
        };
        assert_eq!(
            direction(interpreter.resume(NONE, &mut vars)),
            Some(Some(8))
        );
        assert!(vars.screen_transition.is_running());
        assert!(!vars.screen_transition.holds_events(&vars.transition));
        // The next hero transfer waits for the transition to end.
        assert_eq!(interpreter.resume(NONE, &mut vars), None);
        vars.screen_transition.tick();
        assert_eq!(interpreter.resume(NONE, &mut vars), None);
        vars.screen_transition.tick();
        assert!(!vars.screen_transition.is_running());
        assert_eq!(direction(interpreter.resume(NONE, &mut vars)), Some(None));
        assert_eq!(direction(interpreter.resume(NONE, &mut vars)), Some(None));
        assert!(!vars.screen_transition.is_running(), "mode 0: none");
    }

    #[test]
    fn skips_malformed_transfers() {
        let short = command(130, &[-1, 7, 27]);
        let negative_map = command(130, &[-1, 7, 27, -5, 0]);
        let (mut interpreter, mut vars) = run(&[short, negative_map, command(130, &[-1, 1, 2, 4])]);
        assert_eq!(
            interpreter.resume(NONE, &mut vars),
            Some(InterpreterSignal::MapTransfer {
                target: -1,
                map_id: 4,
                x: 2,
                y: 4,
                flags: 0,
                direction: None,
            })
        );
        assert_eq!(interpreter.take_unsupported().len(), 2);
        let done = interpreter.resume(NONE, &mut vars);
        assert_eq!(done, Some(InterpreterSignal::Completed));
    }

    #[test]
    fn transfers_resolve_their_place_in_half_tiles() {
        // x, y and the map are resolved; flags bit 0
        // keeps half tiles, else they are doubled; map -1 is this map.
        let mut world = EventWorld::default();
        world.databases.system = Some(crate::test_support::test_system_database());
        world.map_info.map_id = 5;
        world.variables.set_int(SCOPE, 2_000_000, 8);
        world.variables.set_int(SCOPE, 2_000_001, -2);
        world.variables.set_int(SCOPE, 2_000_002, -1000);
        let place = |signal: Option<InterpreterSignal>| match signal {
            Some(InterpreterSignal::MapTransfer {
                target,
                map_id,
                x,
                y,
                ..
            }) => Some((target, map_id, x, y)),
            _ => None,
        };
        let commands = [
            command(130, &[-1, 2_000_000, 3, -1, 0]),
            command(130, &[-1, 7, 2_000_000, 2, 1]),
            // -10001: `SysDataBase` type 7 row 1, its map from `V[0]`,
            // its tiles doubled whatever bit 0 says.
            command(130, &[-10001, 1, 0, 0, 1]),
            // A target resolved to -2 is the hero on this map.
            command(130, &[2_000_001, 1, 1, 9, 0]),
            // One resolved to -1000 or less is no one: nothing happens.
            command(130, &[2_000_002, 1, 1, 9, 0]),
            command(130, &[-2, 4, 4, 9, 0]),
            command(130, &[-1, 1, 1, 9, 0]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        let mut resume = || place(interpreter.resume(NONE, &mut world));
        assert_eq!(resume(), Some((-1, 5, 16, 6)));
        assert_eq!(resume(), Some((-1, 2, 7, 8)), "half tiles");
        assert_eq!(resume(), Some((-1, 8, 6, 18)), "row 1 of type 7");
        assert_eq!(resume(), Some((-1, 5, 2, 2)), "resolved -2");
        // The -1000 target runs on to the next: the running map event, which
        // the host is not asked to move.
        assert_eq!(resume(), Some((-1, 9, 2, 2)));
        assert!(interpreter.take_unsupported().is_empty());
        // A row the list does not have skips the command.
        let mut world = EventWorld::default();
        world.databases.system = Some(crate::test_support::test_system_database());
        let (mut interpreter, _) = run(&[command(130, &[-10001, 7, 0, 0, 0])]);
        interpreter.resume(NONE, &mut world);
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    /// Runs `commands` as map event 7 and gives the transfers it asked for.
    fn event_transfers(
        commands: &[EventCommand],
        scope: EventScope,
    ) -> (Vec<EventTransferRequest>, Option<InterpreterSignal>, usize) {
        let mut world = EventWorld::default();
        world.variables.set_int(scope, 2_000_000, 13);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(scope, commands);
        let signal = interpreter.resume(NONE, &mut world);
        let skipped = interpreter.take_unsupported().len();
        (world.event_transfers, signal, skipped)
    }

    #[test]
    fn transfers_of_a_map_event_become_requests_and_do_not_wait() {
        // a v2.x Wolf game's `130 [10, 13, 20, 0, 1]`: flags bit 0 keeps half
        // tiles. The map argument (0 here) is ignored, no transition starts,
        // and the next command runs in the same frame.
        let (requests, signal, _) = event_transfers(
            &[command(130, &[10, 13, 20, 0, 1]), message("after")],
            SCOPE,
        );
        assert_eq!(
            requests,
            [EventTransferRequest {
                event_id: 10,
                x: 13,
                y: 20
            }]
        );
        assert_eq!(signal, shown("after"));
    }

    #[test]
    fn whole_tile_transfers_of_a_map_event_are_doubled() {
        let (requests, _, _) = event_transfers(&[command(130, &[10, 2_000_000, 4, 99, 0])], SCOPE);
        assert_eq!(
            requests,
            [EventTransferRequest {
                event_id: 10,
                x: 26,
                y: 8
            }]
        );
    }

    #[test]
    fn a_transfer_of_minus_two_moves_the_running_event() {
        let (requests, _, _) = event_transfers(&[command(130, &[-2, 3, 5, -1, 1])], SCOPE);
        assert_eq!(
            requests,
            [EventTransferRequest {
                event_id: SCOPE.event_id,
                x: 3,
                y: 5
            }]
        );
        // A common event has no map event to move: nothing is asked.
        let common = EventScope {
            map_id: 1,
            event_id: NO_MAP_EVENT,
        };
        let (requests, signal, skipped) =
            event_transfers(&[command(130, &[-2, 3, 5, -1, 1])], common);
        assert!(requests.is_empty());
        assert_eq!(signal, Some(InterpreterSignal::Completed));
        assert_eq!(skipped, 0);
    }

    #[test]
    fn a_map_event_transfer_to_a_negative_id_is_dropped() {
        // -5 is no map event ID: the command is done, nothing moves.
        let (requests, signal, skipped) =
            event_transfers(&[command(130, &[-5, 3, 5, 0, 1])], SCOPE);
        assert!(requests.is_empty());
        assert_eq!(signal, Some(InterpreterSignal::Completed));
        assert_eq!(skipped, 0);
    }

    /// Runs one 121 command on `dest` = `initial` and returns `dest`.
    fn operate(initial: i32, a: i32, b: i32, flags: i32) -> i32 {
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_000, initial);
        vars.variables.set_int(SCOPE, 2_000_001, 6);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(121, &[1_100_000, a, b, flags])]);
        interpreter.resume(NONE, &mut vars);
        vars.variables.get_int(SCOPE, 1_100_000)
    }

    #[test]
    fn variable_operations_assign_and_update() {
        // Assignment operators (bits 8..12) with a literal operand.
        assert_eq!(operate(10, 3, 0, 0x000), 3, "=");
        assert_eq!(operate(10, 3, 0, 0x100), 13, "+=");
        assert_eq!(operate(10, 3, 0, 0x200), 7, "-=");
        assert_eq!(operate(10, 3, 0, 0x300), 30, "*=");
        assert_eq!(operate(10, 3, 0, 0x400), 3, "/=");
        assert_eq!(operate(10, 3, 0, 0x500), 1, "%=");
        assert_eq!(operate(0, 1, 0, 0x600), 1, "at least 1");
        assert_eq!(operate(5, 1, 0, 0x600), 5);
        assert_eq!(operate(5, 3, 0, 0x700), 3, "at most 3");
        assert_eq!(operate(5, -2, 0, 0x800), 2, "absolute value");
        // Operands combine first (bits 12..16), and resolve references:
        // V1 = 6.
        assert_eq!(operate(0, 2_000_001, 1, 0x1000), 5, "V1 - 1");
        assert_eq!(operate(0, -2, 2_000_001, 0x2000), -12, "-2 * V1");
        assert_eq!(operate(0, 2_000_001, 4, 0x3000), 1, "V1 / 4");
        assert_eq!(operate(0, 2_000_001, 4, 0x4000), 2, "V1 % 4");
        assert_eq!(operate(100, 2_000_001, 4, 0x3200), 99, "-= V1 / 4");
        // Sample Game "Taiga": add 1, then % 2 toggles 0 and 1.
        assert_eq!(operate(operate(0, 1, 0, 0x100), 2, 0, 0x500), 1);
        // Game.exe computes in 64 bits and saturates at ±2,000,000,000.
        assert_eq!(operate(i32::MAX, 1, 0, 0x100), 2_000_000_000, "+=");
        assert_eq!(operate(0, -2_000_000, 2_000, 0x2000), -2_000_000_000, "*");
    }

    #[test]
    fn variable_operators_cover_bits_and_division_by_zero() {
        assert_eq!(operate(0, 12, 10, 0x5000), 8, "and");
        assert_eq!(operate(0, 12, 10, 0x7000), 14, "or");
        assert_eq!(operate(0, 12, 10, 0x8000), 6, "xor");
        assert_eq!(operate(0, 1, 4, 0x9000), 16, "shift left");
        assert_eq!(operate(0, -16, -2, 0x9000), -4, "negative shifts right");
        // Dividing by 0 divides by 1.
        assert_eq!(operate(0, 7, 0, 0x3000), 7, "7 / 0");
        assert_eq!(operate(5, 7, 0, 0x4000), 0, "7 % 0");
        assert_eq!(operate(10, 0, 0, 0x400), 10, "/= 0");
        assert_eq!(operate(10, 0, 0, 0x500), 0, "%= 0");
    }

    #[test]
    fn variable_assignments_9_to_12_are_the_angle_functions() {
        // 9: the angle of (dest, operand) in tenths of a degree, 0..3600.
        assert_eq!(operate(1, 0, 0, 0x900), 0, "east");
        assert_eq!(operate(0, 1, 0, 0x900), 900, "operand 1 above dest 0");
        assert_eq!(operate(-1, 0, 0, 0x900), 1800, "west");
        assert_eq!(operate(-1, -1, 0, 0x900), 2250, "(-1, -1)");
        assert_eq!(operate(0, 0, 0, 0x900), 0, "the origin");
        assert_eq!(operate(7, -1, 0, 0x900), 3519, "(7, -1)");
        // 10 / 11: sine and cosine of the operand, times 1,000, truncated.
        assert_eq!(operate(5, 0, 0, 0xA00), 0);
        assert_eq!(operate(5, 900, 0, 0xA00), 1000);
        assert_eq!(operate(5, 2700, 0, 0xA00), -1000);
        assert_eq!(operate(5, 300, 0, 0xA00), 499, "sin 30 degrees is 0.49999");
        assert_eq!(operate(5, -300, 0, 0xA00), -499);
        assert_eq!(operate(5, 0, 0, 0xB00), 1000);
        assert_eq!(operate(5, 900, 0, 0xB00), 0);
        assert_eq!(operate(5, 1800, 0, 0xB00), -1000);
        // 12: the square root times 1,000, rounded down; 0 below 0.
        assert_eq!(operate(5, 4, 0, 0xC00), 2000);
        assert_eq!(operate(5, 2, 0, 0xC00), 1414);
        assert_eq!(operate(5, -4, 0, 0xC00), 0);
        // After the operands combine: sqrt(3 + 1).
        assert_eq!(operate(5, 3, 1, 0xC00), 2000);
        // Real-number calculation takes the value truncated.
        assert_eq!(operate(5, 900, 0, 0xA02), 1000);
        // Operator 15 (and above) of the second operation is the editor's
        // "none": the value is the first operand. Angle (9) then takes the
        // two operands as X and Y, and the destination is not an input:
        // `121 [.., a, b, 0xF900]`.
        assert_eq!(operate(7, 0, 1, 0xF900), 900, "north: x 0, y 1");
        assert_eq!(operate(7, 1, 0, 0xF900), 0, "east");
        assert_eq!(operate(7, -1, 0, 0xF900), 1800, "west");
        assert_eq!(operate(7, -1, -1, 0xF900), 2250);
        assert_eq!(operate(7, 0, 0, 0xF900), 0, "the origin");
        assert_eq!(operate(7, 42, 99, 0xF000), 42, "no second operation");
        assert_eq!(operate(7, 42, 99, 0xA000), 42, "any operator above 9");
        assert_eq!(operate(5, 4, 0, 0xC02), 2000);
        // The other unary codes with the editor's "none" combine operator
        // (`0xF`) take the first operand alone, and the destination is not
        // an input either: Abs, sin, cos and the square root.
        assert_eq!(operate(5, -7, 99, 0xF800), 7, "abs");
        assert_eq!(operate(5, 900, 99, 0xFA00), 1000, "sin 90 degrees");
        assert_eq!(operate(5, 0, 99, 0xFB00), 1000, "cos 0");
        assert_eq!(operate(5, 4, 99, 0xFC00), 2000, "sqrt");
        // The real-number flag keeps the angle reading X and Y.
        assert_eq!(operate(7, 0, 1, 0xF902), 900, "real angle");
        assert_eq!(operate(7, -1, 0, 0xF902), 1800);
    }

    #[test]
    fn angle_assignments_work_in_the_database_and_information_commands() {
        assert_eq!(assign(12, 0, 9), Some(3000));
        assert_eq!(assign(9, 1, 0), Some(0));
        assert_eq!(assign(9, -1, 0), Some(1800));
        assert_eq!(assign(13, 1, 0), None);
        assert_eq!(assign_variable(11, 0, 1800), Some(-1000));
        assert_eq!(assign_variable(13, 0, 0), None);
    }

    #[test]
    fn variable_flags_clamp_compute_real_numbers_and_read_literals() {
        // 0x01: "Limit Result to ±999999" (CE 165 HP recovery).
        assert_eq!(operate(999_990, 20, 0, 0x101), 999_999);
        assert_eq!(operate(0, -5_000_000, 0, 0x001), -999_999);
        // 0x02: real numbers, truncated toward 0. CE 165 "Attack influence"
        // is C[34] *= Attack / 100; in integers 30 / 100 would be 0.
        assert_eq!(operate(50, 30, 100, 0x3302), 15);
        assert_eq!(operate(50, 30, 100, 0x3300), 0, "integer");
        assert_eq!(operate(-7, 2, 0, 0x0402), -3, "truncated toward 0");
        assert_eq!(operate(10, 1, 4, 0x1102), 7, "+= 1 - 4");
        // Assignment 5 in real numbers is the remainder (a game's
        // `121 [.., 4, 0, 1282]`); a divisor of 0 divides by 1.
        assert_eq!(operate(17, 5, 0, 0x0502), 2, "17 % 5");
        assert_eq!(operate(-7, 2, 0, 0x0502), -1, "sign of the dividend");
        assert_eq!(operate(17, 0, 0, 0x0502), 0, "% 0 acts as % 1");
        // 0x04 / 0x08: operands that look like references are numbers
        // (V1 = 6).
        assert_eq!(operate(0, 2_000_001, 0, 0x000), 6);
        assert_eq!(operate(0, 2_000_001, 0, 0x004), 2_000_001);
        assert_eq!(operate(0, 2, 2_000_001, 0x2000), 12);
        assert_eq!(operate(0, 2, 1_000_000, 0x2008), 2_000_000);
    }

    #[test]
    fn variable_flags_read_and_write_through_references() {
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_002, 77);
        world.variables.set_int(SCOPE, 2_000_010, 2);
        world.variables.set_string(3_000_000, " 42 apples");
        let commands = [
            // CE 37 "Select an enemy group at random": the roll plus the
            // first reference names the variable, read through with 0x20.
            command(121, &[2_000_010, 2_000_000, 0, 0x104]),
            command(121, &[2_000_011, 2_000_010, 0, 0x20]),
            // CE 39: the leader's field reference, then *ref = 4 (0x10).
            command(121, &[2_000_012, 2_000_005, 0, 0x04]),
            command(121, &[2_000_012, 9, 0, 0x10]),
            // 0x40: b read through V10 (2000002 -> 77).
            command(121, &[2_000_013, 1, 2_000_010, 0x2040]),
            // A string variable reads as a number.
            command(121, &[2_000_014, 3_000_000, 1, 0x1000]),
            // An indirect value below 1,000,000 is an error: skipped.
            command(121, &[2_000_015, 5, 0, 0x20]),
            command(121, &[2_000_016, 0, 0, 0x10]),
        ];
        let world = run_to_end(&commands, world);
        let v = |n: i32| world.variables.get_int(SCOPE, 2_000_000 + n);
        assert_eq!((v(10), v(11)), (2_000_002, 77));
        assert_eq!((v(12), v(5)), (2_000_005, 9));
        assert_eq!(v(13), 77);
        assert_eq!(v(14), 41);
        assert_eq!((v(15), v(16)), (0, 0));
    }

    #[test]
    fn trailing_padding_after_the_flags_is_ignored() {
        // The editor pads the arguments with zeroes up to seven; the count is
        // read only under the range flag.
        let world = run_to_end(
            &[command(121, &[2_000_000, 42, 0, 0, 0, 0, 0])],
            EventWorld::default(),
        );
        assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 42);
    }

    #[test]
    fn undecoded_variable_operations_change_nothing() {
        for flags in [0x0080, 0x0D00, 0x0D02, 0x20000] {
            assert_eq!(operate(10, 3, 1, flags), 10, "{flags:#x}");
        }
        assert_eq!(operate(10, 3, 1, 0x20), 10, "indirect below 1,000,000");
        let mut vars = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        let odd = command(121, &[1_100_000, 5, 0, 0x10000]);
        let negative = command(121, &[1_100_000, 5, 0, 0x10000, -1]);
        interpreter.start(SCOPE, &[odd, negative, command(121, &[1_600_000, 5, 0, 0])]);
        interpreter.resume(NONE, &mut vars);
        // Only the frame's command count moved (one per command and one
        // for the list end).
        assert_eq!(vars.variables.frame_commands, 5);
        vars.variables.frame_commands = 0;
        assert_eq!(vars, EventWorld::default());
    }

    #[test]
    fn string_operations_assign_literals() {
        // Sample Game "Cook (Bakery)".
        let text = |s: &str| vec![WolfString::new(s)];
        let set = EventCommand {
            str_args: text("Eat here (Learn a skill)"),
            ..command(122, &[3_000_000, 0, 0])
        };
        let (mut interpreter, mut vars) = run(&[set]);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(vars.variables.string(0), "Eat here (Learn a skill)");
        let clear = EventCommand {
            str_args: text(""),
            ..command(122, &[3_000_000, 0])
        };
        let append = |s: &str| EventCommand {
            str_args: text(s),
            ..command(122, &[3_000_000, 256])
        };
        interpreter.start(SCOPE, &[clear, append("x"), append("y")]);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(vars.variables.string(0), "xy");
    }

    #[test]
    fn a_source_two_that_names_no_string_variable_writes_the_error_text() {
        // A common event's `122` on a variable that holds a number:
        // `[S0, 2, 1600023]` where 1600023 holds a number.
        let (mut interpreter, mut world) = run(&[command(122, &[3_000_000, 2, 1_600_023])]);
        world.variables.set_int(SCOPE, 1_600_023, 100);
        world.variables.set_string(3_000_000, "old");
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(world.variables.string(0), "<<\"ERROR\">>");
    }

    #[test]
    fn keyboard_input_waits_for_the_host_and_appends_or_cancels() {
        // SampleMapA event 7 line 38: `[S0, 0x1003, 30]`, then a message.
        let input = command(122, &[3_000_000, 0x1003, 30]);
        let then = message("done");
        let (mut interpreter, mut world) = run(&[input.clone(), then.clone()]);
        world.variables.set_string(3_000_000, "old");
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(
            world.text_input.request(),
            Some(&TextInputRequest {
                max_chars: 30,
                initial: None,
                cancellable: true,
            })
        );
        assert_eq!(world.variables.string(0), "", "`=` stores the empty source");
        // Unanswered: the event waits.
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        world
            .text_input
            .answer(TextInputAnswer::Entered("Taro\u{1}".to_owned()));
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::ShowMessage("done".to_owned())),
            "the event goes on in the same turn"
        );
        assert_eq!(world.variables.string(0), "Taro");
        assert_eq!(world.text_input.request(), None);
        // `+=` with the initial text shown (0x2000), cancelled: the text
        // before stays.
        let append = command(122, &[3_000_000, 0x2103, 8]);
        let (mut interpreter, mut world) = run(&[append]);
        world.variables.set_string(3_000_000, "Hero");
        interpreter.resume(NONE, &mut world);
        let request = world.text_input.request().cloned();
        assert_eq!(
            request.map(|r| (r.initial, r.cancellable)),
            Some((Some("Hero".to_owned()), false))
        );
        world.text_input.answer(TextInputAnswer::Cancelled);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(world.variables.string(0), "Hero");
    }

    #[test]
    fn system_string_68_mirrors_the_input_box_while_it_runs() {
        // Game.exe copies the box into system string 68 every frame
        // the event waits, the last text staying after the end.
        let input = command(122, &[3_000_000, 0x2003, 30]);
        let (mut interpreter, mut world) = run(&[input]);
        world.variables.set_string(3_000_000, "Ed");
        world.text_input.set_typed("ignored: no input open");
        assert_eq!(world.text_input.typed(), "");
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.text_input.typed(), "Ed", "the initial text (0x2000)");
        interpreter.resume(NONE, &mut world);
        let sys68 = |world: &EventWorld| {
            world
                .variables
                .system_string(SYSTEM_STRING_KEYBOARD_INPUT)
                .to_owned()
        };
        assert_eq!(sys68(&world), "Ed");
        world.text_input.set_typed("Edy");
        interpreter.resume(NONE, &mut world);
        assert_eq!(sys68(&world), "Edy");
        world
            .text_input
            .answer(TextInputAnswer::Entered("Edy".to_owned()));
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), "Edy");
        assert_eq!(sys68(&world), "Edy");
    }

    #[test]
    fn special_commands_answer_into_strings_and_numbers() {
        // SampleMapA event 19 (Taiga): `[S0, 0x40200, 0]`.
        let special = |dest: i32, text: &str| EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[dest, 0x40200, 0])
        };
        let lookup = "<<GET_COMMONEVENT_ID_FROM_NAME>>■Switch Pixel Movement";
        let (mut interpreter, mut world) = run(&[
            special(3_000_000, lookup),
            special(2_000_000, lookup),
            special(3_000_001, "<<GET_MAPEVENT_ID_FROM_NAME>>Taiga"),
            special(3_000_002, "<<GET_STRING_BYTE_COUNT>>abc"),
            special(3_000_003, "no command"),
        ]);
        world.common_events = CommonEvents::new(&[test_common_event(
            126,
            "■Switch Pixel Movement",
            0,
            0,
            None,
            vec![],
        )]);
        world.map_event_names = vec![(19, "Taiga".to_owned())];
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), "126");
        assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 126, "atoi");
        assert_eq!(world.variables.string(1), "19");
        assert_eq!(world.variables.string(2), "3");
        assert_eq!(
            world.variables.string(3),
            "<<Error>> Missing \"<<\"\nno command"
        );
        assert!(interpreter.take_unsupported().is_empty());
    }

    #[test]
    fn load_file_of_a_special_command_runs_it() {
        // A game's `122 [S0, 0x500, 0, 1]` names `<<MAKE_EVENT..>>`, which
        // answers the new event's ID; a command the engine does not know
        // answers nothing, and neither is skipped.
        let load = |dest: i32, text: &str| EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[dest, 0x500, 0, 1])
        };
        let (mut interpreter, mut world) = run(&[
            load(3_000_000, "<<MAKE_EVENT/X=3/Y=4>>"),
            load(3_000_001, "<<NOT_A_COMMAND>>x"),
        ]);
        world.variables.set_string(1, "stale");
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), "999");
        assert_eq!(world.variables.string(1), "");
        assert!(interpreter.take_unsupported().is_empty());
    }

    #[test]
    fn speech_without_a_voice_leaves_its_text() {
        // SampleMapA event 23 (Voice Synth Witch): no speech host, so the
        // command's text stays in the variable, and nothing is skipped.
        let text = "<<MS_VOICE_PLAY/SPEED=1/VOL=100/VOICE=Microsoft Zira Desktop - English (United States)>>Hi there!";
        let speak = EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[3_000_000, 0x40200, 0])
        };
        let (mut interpreter, mut world) = run(&[speak]);
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), text);
        assert!(interpreter.take_unsupported().is_empty());
    }

    /// Files in memory.
    #[derive(Default)]
    struct MemoryFiles(std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>>);

    impl crate::string_command::StringHost for MemoryFiles {
        fn read_file(&self, path: &str) -> Option<Vec<u8>> {
            self.0.borrow().get(path).cloned()
        }

        fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
            self.0.borrow_mut().insert(path.to_owned(), bytes.to_vec());
            true
        }
    }

    /// A 6 x 3 floor of real tiles as a `MapInfo`: the hero on (0, 1) and
    /// event 5, with a graphic, on (3, 1).
    fn find_path_map() -> MapInfo {
        use crate::collision::MapCollision;
        use crate::contact::HalfPoint;
        use crate::map_info::{CharacterInfo, EventInfo};
        use crate::native_characters::LiveEvent;
        use crate::test_support::{map, tileset};
        let ground = [1u32; 18];
        let layout = map(6, 3, &[&ground]);
        let mut tiles = tileset(&[]);
        tiles.auto_tile_files = (1..=31)
            .map(|n| WolfString::new(format!("MapChip/Auto{n}.png")))
            .collect();
        let grid = MapCollision::new(&layout, &tiles).grid();
        let character = |x, y| CharacterInfo {
            position: HalfPoint::of_tile(x, y),
            ..CharacterInfo::default()
        };
        let mut npc = character(3, 1);
        npc.solid = true;
        npc.event = Some(EventInfo {
            id: 5,
            page: Some(0),
            trigger: 0,
            range: (0, 0),
            erased: false,
        });
        MapInfo {
            size: (6, 3),
            hero: character(0, 1),
            events: vec![npc],
            graphics: vec!["CharaChip/npc.png".to_owned()],
            looks: vec![LiveEvent::of_page(Some(0), None)],
            tile_size: 32,
            grid: std::sync::Arc::new(grid),
            ..MapInfo::default()
        }
    }

    #[test]
    fn find_path_dir_answers_through_command_122() {
        // CE 40's form: the string command with the hidden-code flag 0x40200.
        let ask = |dest, text: &str| EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[dest, 262_656, 0])
        };
        let (mut interpreter, mut world) = run(&[
            ask(
                3_000_000,
                "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=5/EY=1/LEN=1/EXE=20000/MOVE_EV=-999>>",
            ),
            ask(
                3_000_001,
                "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=5/EY=1/POS/EXE=20000/MOVE_EV=-2>>",
            ),
            ask(
                3_000_002,
                "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=3/EY=1/LEN=1/EXE=20000/MOVE_EV=-2>>",
            ),
            ask(3_000_003, "<<XY_FIND_PATH_DIR8/SX=0/SY=0/EX=1/EY=1>>"),
        ]);
        world.map_info = find_path_map();
        interpreter.resume(NONE, &mut world);
        // No mover: the NPC is ignored and the way is straight.
        assert_eq!(world.variables.string(0), "6");
        // The hero walks around the NPC on (3, 1) and still arrives.
        let route = world.variables.string(1).to_owned();
        assert!(
            route.starts_with("1,1/") && route.ends_with("5,1/END"),
            "{route}"
        );
        assert!(!route.contains("3,1/"), "{route}");
        // The NPC's own tile can be a destination (the 2x2 rule).
        assert_eq!(world.variables.string(2), "6");
        // The sibling command is read like the plain one.
        let skipped = interpreter.take_unsupported();
        assert_eq!(skipped.iter().map(|c| c.index).collect::<Vec<_>>(), []);
        assert_eq!(world.variables.string(3), "3/END");
    }

    #[test]
    fn find_path_dir_stores_its_path_in_the_xy_array_it_names() {
        let ask = |dest, text: &str| EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[dest, 262_656, 0])
        };
        let assign = |dest, text: &str| EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[dest, 0, 0])
        };
        let (mut interpreter, mut world) = run(&[
            ask(
                3_000_000,
                "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=3/EY=1/POS/XY=4/MOVE_EV=-999>>",
            ),
            ask(
                3_000_001,
                "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=2/EY=1/XYN=Route/MOVE_EV=-999>>",
            ),
            assign(
                3_000_002,
                "\\xy[4:0:0],\\xy[4:2:0],\\xy[4:2:1],\\xyN[Route:1:0],\\xyN[Route:1:1],\\xyN[4:0:0]",
            ),
            // A path that is not found leaves the array as it is.
            ask(
                3_000_003,
                "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=99/EY=99/XY=4/MOVE_EV=-999>>",
            ),
        ]);
        world.map_info = find_path_map();
        interpreter.resume(NONE, &mut world);
        // The answers are the usual ones.
        assert_eq!(world.variables.string(0), "1,1/2,1/3,1/END");
        assert_eq!(world.variables.string(1), "66/END");
        // Array 4 holds the tiles; array "Route" the moves; the two
        // namespaces do not meet (`\xyN[4:..]` is a name, not array 4).
        assert_eq!(world.variables.string(2), "1,3,1,1,0,0");
        let numbered = world.databases.xy_arrays.numeric(4).expect("array 4");
        assert_eq!(numbered.column_count(), 3);
        assert!(interpreter.take_unsupported().is_empty());
        assert_eq!(numbered.get(2, 0), 3);
    }

    #[test]
    fn files_load_into_and_save_from_string_variables() {
        let named = |op: i32, dest: i32, file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(122, &[dest, op, 0])
        };
        let files = Rc::new(MemoryFiles::default());
        let (mut interpreter, mut world) = run(&[
            named(0x600, 3_000_000, "Save/note.txt"),
            named(0x600, 3_000_000, "../escape.txt"),
            named(0x500, 3_000_001, "Save/note.txt"),
            named(0x500, 3_000_002, "Save/missing.txt"),
        ]);
        world.strings = StringServices::new(files.clone());
        world.variables.set_string(3_000_000, "line \\v[3]");
        world.variables.set_string(3_000_002, "kept");
        world.variables.set_int(SCOPE, 2_000_003, 7);
        interpreter.resume(NONE, &mut world);
        let stored = files.0.borrow();
        assert_eq!(
            stored.get("Save/note.txt").map(Vec::as_slice),
            Some(&b"line \\v[3]"[..])
        );
        assert!(!stored.contains_key("../escape.txt"), "refused");
        // Loading expands the value codes; a missing file changes nothing.
        assert_eq!(world.variables.string(1), "line 7");
        assert_eq!(world.variables.string(2), "kept");
        assert_eq!(
            world.variables.string(0),
            "line \\v[3]",
            "saving stores nothing"
        );
    }

    /// Folders in memory: each path lists its entries.
    #[derive(Default)]
    struct MemoryFolders {
        folders: std::collections::HashMap<String, Vec<String>>,
        files: std::collections::HashMap<String, Vec<u8>>,
    }

    impl crate::string_command::StringHost for MemoryFolders {
        fn read_file(&self, path: &str) -> Option<Vec<u8>> {
            self.files.get(path).cloned()
        }

        fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
            self.folders.get(folder_path).cloned()
        }
    }

    #[test]
    fn folder_listings_join_the_names_and_flag_missing_folders() {
        // Game.exe: names joined by "\n"; an empty path, a path
        // that is no folder and a host that cannot list answer `<<ERROR>>`;
        // trailing slashes are trimmed; an empty folder lists as "".
        let named = |dest: i32, file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(122, &[dest, 0x700, 0])
        };
        let commands = [
            named(3_000_000, "Save/"),
            named(3_000_001, "Save\\\\"),
            named(3_000_002, "Empty"),
            named(3_000_003, "Missing"),
            named(3_000_004, ""),
            named(3_000_005, "/"),
        ];
        let mut host = MemoryFolders::default();
        host.folders.insert(
            "Save".to_owned(),
            vec!["a.sav".to_owned(), "b.sav".to_owned()],
        );
        host.folders.insert("Empty".to_owned(), Vec::new());
        let (mut interpreter, mut world) = run(&commands);
        world.strings = StringServices::new(Rc::new(host));
        for dest in 0..6 {
            world.variables.set_string(3_000_000 + dest, "stale");
        }
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), "a.sav\nb.sav");
        assert_eq!(world.variables.string(1), "a.sav\nb.sav");
        assert_eq!(world.variables.string(2), "");
        assert_eq!(world.variables.string(3), "<<ERROR>>");
        assert_eq!(world.variables.string(4), "<<ERROR>>");
        assert_eq!(world.variables.string(5), "<<ERROR>>");
        assert!(interpreter.take_unsupported().is_empty());

        // Without a host nothing can be listed.
        let (mut interpreter, mut world) = run(&commands[..1]);
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), "<<ERROR>>");
    }

    /// Command 122 Load File (`0x500`) of `file` into `S[0]`, which held
    /// "original", with the adjusted version (system variable 114) `version`.
    fn load_file_into_original(file: &str, version: i32) -> String {
        let load = EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(122, &[3_000_000, 0x500, 0])
        };
        let (mut interpreter, mut world) = run(&[load]);
        world.strings = StringServices::new(Rc::new(MemoryFolders::default()));
        world.variables.set_string(3_000_000, "original");
        world.variables.set_int(SCOPE, 9_000_114, version);
        interpreter.resume(NONE, &mut world);
        assert!(interpreter.take_unsupported().is_empty());
        world.variables.string(0).to_owned()
    }

    #[test]
    fn load_file_empty_path_writes_no_file_at_every_version() {
        // Game.exe 3.735's handler tests the name before opening it and has
        // no version compare besides 340: the Game.dat version does not
        // matter (3730 would not be a version of this scale anyway: 3.730
        // is 373).
        for version in [330, 372, 373, 3729, 3730] {
            assert_eq!(
                load_file_into_original("", version),
                "<NoFile>",
                "{version}"
            );
        }
    }

    #[test]
    fn load_file_missing_named_path_leaves_dest_unchanged_across_versions() {
        for version in [330, 373, 3729, 3730] {
            assert_eq!(
                load_file_into_original("nonexistent_file.txt", version),
                "original",
                "{version}"
            );
        }
    }

    #[test]
    fn decrypting_loads_replace_the_destination_or_answer_no_file() {
        // Game.exe: the destination is not read first; a file
        // that cannot be opened answers `<NoFile>`.
        let named = |dest: i32, file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(122, &[dest, 0xe00, 0])
        };
        let mut host = MemoryFolders::default();
        host.files
            .insert("Save/note.txt".to_owned(), b"hello".to_vec());
        let (mut interpreter, mut world) =
            run(&[named(3_000_000, "Save/note.txt"), named(3_000_001, "gone")]);
        world.strings = StringServices::new(Rc::new(host));
        world.variables.set_string(3_000_000, "old");
        world.variables.set_string(3_000_001, "old");
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.variables.string(0), "hello");
        assert_eq!(world.variables.string(1), "<NoFile>");
        assert!(interpreter.take_unsupported().is_empty());
    }

    /// The frame command count after `commands` run to their end on a
    /// store whose `S[0]` holds "abc" and whose host has "Save/note.txt".
    fn frame_cost_of(commands: &[EventCommand]) -> (u32, u64) {
        let mut host = MemoryFolders::default();
        host.files
            .insert("Save/note.txt".to_owned(), b"hello".to_vec());
        let (mut interpreter, mut world) = run(commands);
        world.strings = StringServices::new(Rc::new(host));
        world.variables.set_string(3_000_000, "abc");
        interpreter.resume(NONE, &mut world);
        (world.variables.frame_commands, interpreter.executed())
    }

    /// A command 122 of `flags` over "Save/note.txt".
    fn string_cost_op(flags: i32) -> EventCommand {
        string_op(3_000_000, flags, &["Save/note.txt"])
    }

    #[test]
    fn plain_string_commands_cost_one_step_each() {
        // The step, the list end and the step that finds nothing left.
        assert_eq!(frame_cost_of(&[string_cost_op(0)]), (3, 3));
    }

    #[test]
    fn file_and_regex_string_operations_cost_fifty_extra_steps() {
        // Game.exe adds 50 on Load File, Save to File, Load (Decrypt) and
        // the regex replace / extract forms (the last three are not
        // modelled, the cost is still charged).
        let (plain, _) = frame_cost_of(&[string_cost_op(0)]);
        for flags in [0x500, 0x600, 0xe00, 0x40400, 0x40500, 0x40600] {
            assert_eq!(
                frame_cost_of(&[string_cost_op(flags)]),
                (plain + 50, u64::from(plain) + 50),
                "flags {flags:#x}"
            );
        }
        // The other operations stay at one step.
        for flags in [0x100, 0x200, 0x900, 0x700] {
            assert_eq!(
                frame_cost_of(&[string_cost_op(flags)]).0,
                plain,
                "{flags:#x}"
            );
        }
    }

    #[test]
    fn save_file_reads_cost_ten_extra_steps_like_writes() {
        let (empty, _) = frame_cost_of(&[]);
        let read = command(221, &[2_000_001, 3, 2_000_000, 0]);
        let write = command(222, &[2_000_001, 3, 2_000_000, 0]);
        assert_eq!(frame_cost_of(&[read]).0, empty + 1 + 10);
        assert_eq!(frame_cost_of(&[write]).0, empty + 1 + 10, "as a write");
    }

    #[test]
    fn the_frame_count_is_what_system_variable_108_reads() {
        let mut world = EventWorld::default();
        assert_eq!(world.variables.system_var(108), 0);
        world.variables.frame_commands = 77;
        assert_eq!(world.variables.system_var(108), 77);
        assert_eq!(world.variables.get_int(SCOPE, 9_000_108), 77);
    }

    #[test]
    fn string_operations_expand_value_codes_first() {
        // Sample Game CE 179 "Enemy: Draw One" lines 197 / 203: C[7] holds
        // the enemy name, then becomes the picture text built around it.
        let text = |s: &str| vec![WolfString::new(s)];
        let name = EventCommand {
            str_args: text("Slime"),
            ..command(122, &[1_600_007, 0])
        };
        let label = EventCommand {
            str_args: text("\\-[1]<C>\\E\\f[\\cself[17]]\\cself[7]"),
            ..command(122, &[1_600_007, 0])
        };
        let hp = EventCommand {
            str_args: text("\n\\cself[8] \\font[1]\\cself[90]"),
            ..command(122, &[1_600_007, 256])
        };
        let hp_name = EventCommand {
            str_args: text("HP"),
            ..command(122, &[1_600_008, 0])
        };
        let body = vec![
            command(121, &[1_600_017, 12, 0, 0]),
            command(121, &[1_600_090, 35, 0, 0]),
            name,
            label,
            hp_name,
            hp,
        ];
        let events = vec![test_common_event(179, "enemy", 0, 0, None, body)];
        let world = run_to_end(&[command(210, &[500_179, 0])], world_with(events));
        assert_eq!(
            world.common_selves.get(179).map(|c| c.string(7)),
            Some("\\-[1]<C>\\E\\f[12]Slime\nHP \\font[1]35"),
            "value codes expanded, formatting codes kept"
        );
    }

    #[test]
    fn the_click_move_splits_the_next_cell_from_a_route_string() {
        // Woditor 3.733 sample, common event 40 lines 312..317: C[8] and
        // C[9] copy C[5], then keep what is before and after the ",", and
        // the numeric copies read "19/" and "19/END" as 19.
        let cut = |dest, mode| EventCommand {
            str_args: vec![WolfString::new(",")],
            ..command(122, &[dest, mode, 0])
        };
        let body = vec![
            command(122, &[1_600_008, 1, 1_600_005]),
            cut(1_600_008, 2560),
            command(122, &[1_600_009, 1, 1_600_005]),
            cut(1_600_009, 2816),
            command(121, &[1_600_054, 1_600_008, 0, 0]),
            command(121, &[1_600_055, 1_600_009, 0, 0]),
        ];
        for (route, cell) in [("14,19/", (14, 19)), ("14,19/END", (14, 19))] {
            let mut world = world_with(vec![test_common_event(
                40,
                "move",
                0,
                0,
                None,
                body.clone(),
            )]);
            world.common_selves.get_mut(40).set_string(5, route);
            let world = run_to_end(&[command(210, &[500_040, 0])], world);
            let cself = world.common_selves.get(40).unwrap();
            assert_eq!(
                (cself.int(54), cself.int(55)),
                cell,
                "{route:?}: {:?} / {:?}",
                cself.string(8),
                cself.string(9)
            );
        }
    }

    #[test]
    fn string_operations_copy_string_variables() {
        // CE 182 line 49 copies `C[5]` into `C[9]`; CE 188 line 11 keeps
        // the playing BGM's file (system string 33).
        let body = vec![
            command(122, &[1_600_009, 1, 1_600_005]),
            command(122, &[1_600_008, 1, 9_900_033]),
            command(122, &[1_600_008, 0x101, 3_000_000]),
            // A number is not read as a string: skipped.
            command(122, &[1_600_007, 1, 2_000_000]),
        ];
        let mut world = world_with(vec![test_common_event(182, "msg", 0, 1, None, body)]);
        world.variables.set_string(3_000_000, "!");
        world
            .variables
            .system_strings
            .insert(33, "BGM/Battle.mid".to_owned());
        world.variables.set_string(3_000_002, "Wolfarl attacks");
        // One string argument, by reference (`S[2]`), into `C[5]`.
        let call = command(210, &[500_182, 0x10, 3_000_002]);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[call]);
        interpreter.resume(NONE, &mut world);
        let cself = world.common_selves.get(182).unwrap();
        assert_eq!(cself.string(9), "Wolfarl attacks");
        assert_eq!(cself.string(8), "BGM/Battle.mid!");
        assert_eq!(cself.string(7), "");
        assert_eq!(interpreter.take_unsupported().len(), 1);
        // Remove All (CE 188 lines 236 / 237), again after each removal.
        let strip = |part: &str| EventCommand {
            str_args: vec![WolfString::new(part)],
            ..command(122, &[3_000_000, 0x800])
        };
        let world = run_to_end(
            &[strip("Data\\"), strip("Data/"), strip("")],
            with_s0("Data\\BGM/DaData/ta/Battle.mid"),
        );
        assert_eq!(world.variables.string(0), "BGM/Battle.mid");
        // System strings are not written by events.
        let world = run_to_end(&[command(122, &[9_900_033, 1, 3_000_000])], with_s0("x"));
        assert_eq!(world.variables.system_string(33), "");
    }

    /// Command 122 with flags `flags` on `S[0]`, a literal `texts`.
    fn string_op(dest: i32, flags: i32, texts: &[&str]) -> EventCommand {
        EventCommand {
            str_args: texts.iter().map(|t| WolfString::new(*t)).collect(),
            ..command(122, &[dest, flags, 0])
        }
    }

    #[test]
    fn string_operations_take_first_lines_and_characters() {
        // CE 70 line 333 / CE 186 line 362: `C[8]` takes the first line
        // cut off `C[7]` (`[dest, 0x301, src]`).
        let mut world = with_s0("Slime appeared!\r\nSlime B appeared!\nEnd");
        world.variables.set_string(3_000_001, "no break");
        let world = run_to_end(
            &[
                command(122, &[3_000_002, 0x301, 3_000_000]),
                command(122, &[3_000_003, 0x201, 3_000_000]),
                command(122, &[3_000_004, 0x301, 3_000_001]),
                command(122, &[3_000_005, 0x401, 3_000_004]),
            ],
            world,
        );
        let s = |n| world.variables.string(n).to_owned();
        // The `\r` before the break stays with the line.
        assert_eq!(s(2), "Slime appeared!\r");
        // Copy reads the cut source again: its next line, uncut.
        assert_eq!(s(3), "Slime B appeared!");
        assert_eq!(s(0), "Slime B appeared!\nEnd");
        // No line break: all of it, and the source is left empty; then its
        // first character is cut off in turn.
        assert_eq!(s(1), "");
        assert_eq!((s(5).as_str(), s(4).as_str()), ("n", "o break"));
        // First characters are whole UTF-8 characters.
        let world = run_to_end(
            &[command(122, &[3_000_001, 0x401, 3_000_000])],
            with_s0("ウルフ"),
        );
        assert_eq!(
            (world.variables.string(1), world.variables.string(0)),
            ("ウ", "ルフ")
        );
    }

    #[test]
    fn cut_last_character_takes_the_last_character_off_the_source() {
        // A text-input loop's `122 [C8, 0x40101, C7]` takes the
        // last character of the typed text, a backspace.
        let mut world = with_s0("abc");
        world.variables.set_string(3_000_002, "");
        let world = run_to_end(
            &[
                command(122, &[3_000_001, 0x40101, 3_000_000]),
                command(122, &[3_000_003, 0x40101, 3_000_002]),
            ],
            world,
        );
        let s = |n| world.variables.string(n).to_owned();
        assert_eq!((s(1).as_str(), s(0).as_str()), ("c", "ab"));
        // An empty source gives an empty character and stays empty.
        assert_eq!((s(3).as_str(), s(2).as_str()), ("", ""));
        // The last character is a whole UTF-8 character.
        let world = run_to_end(
            &[command(122, &[3_000_001, 0x40101, 3_000_000])],
            with_s0("ウルフ"),
        );
        assert_eq!(
            (world.variables.string(1), world.variables.string(0)),
            ("フ", "ウル")
        );
    }

    #[test]
    fn string_operations_replace_and_cut_around_a_text() {
        // CE 101 / 184 / 186 line 35: the typed `\n` becomes a line break
        // (`0x900`, the replacement in `str_args[1]`).
        let world = run_to_end(
            &[string_op(3_000_000, 0x900, &["\\n", "\n"])],
            with_s0("Line 1\\nLine 2\\n"),
        );
        assert_eq!(world.variables.string(0), "Line 1\nLine 2\n");
        // The search goes on past the text put in, so it cannot loop.
        let world = run_to_end(&[string_op(3_000_000, 0x900, &["a", "aa"])], with_s0("aba"));
        assert_eq!(world.variables.string(0), "aabaa");
        // Cut Up To / Cut After: the text before / after the first match.
        let cut = |flags, part: &str| {
            run_to_end(
                &[string_op(3_000_000, flags, &[part])],
                with_s0("key=value=2"),
            )
            .variables
            .string(0)
            .to_owned()
        };
        assert_eq!(cut(0xA00, "="), "key");
        assert_eq!(cut(0xB00, "="), "value=2");
        assert_eq!(cut(0xA00, "?"), "<<NotFound>>");
        assert_eq!(cut(0xB00, "?"), "<<NotFound>>");
    }

    #[test]
    fn string_operations_follow_variables_and_fill_numbers() {
        // Source 2: V[0] names the string variable to read;
        // flag 0x10: V[1] names the destination.
        let mut world = with_s0("from S0");
        world.variables.set_int(SCOPE, 2_000_000, 3_000_000);
        world.variables.set_int(SCOPE, 2_000_001, 3_000_004);
        world.variables.set_string(3_000_002, "direct");
        let world = run_to_end(
            &[
                command(122, &[3_000_003, 2, 2_000_000]),
                command(122, &[2_000_001, 0x12, 3_000_002]),
                // A number destination takes the text read with `atoi`.
                string_op(2_000_005, 0, &[" -42 apples"]),
            ],
            world,
        );
        assert_eq!(world.variables.string(3), "from S0");
        assert_eq!(world.variables.string(4), "direct");
        assert_eq!(world.variables.get_int(SCOPE, 2_000_005), -42);
    }

    /// Sample Game "Dungeon Door": two cases, `self0 >= 1` and `self0 == 0`.
    fn door() -> Vec<EventCommand> {
        vec![
            command(111, &[2, 1_100_000, 1, 1, 1_100_000, 0, 2]),
            command(401, &[1]),
            at(1, message("open")),
            at(1, command(0, &[])),
            command(401, &[2]),
            at(1, message("locked")),
            at(1, command(0, &[])),
            command(499, &[]),
            message("after"),
        ]
    }

    #[test]
    fn conditions_run_the_first_case_that_holds() {
        assert_eq!(
            messages_with(&door(), EventWorld::default()),
            ["locked", "after"]
        );
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_000, 3);
        assert_eq!(messages_with(&door(), vars), ["open", "after"]);
        // Neither holds: straight to the end.
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_000, -1);
        assert_eq!(messages_with(&door(), vars), ["after"]);
    }

    #[test]
    fn an_else_marker_runs_when_the_header_does_not_flag_it() {
        // The Woditor 3.733 sample's common event 40 holds `111 [1, ..]`
        // (count 1, no 0x10) followed by a `420` else case, and its comments
        // describe that case running: the marker, not the flag, makes it.
        let branch = vec![
            command(111, &[0x01, 2_000_000, 1, 2]),
            command(401, &[1]),
            at(1, message("yes")),
            command(420, &[0]),
            at(1, message("no")),
            command(499, &[]),
            message("after"),
        ];
        for (value, expected) in [(1, ["yes", "after"]), (0, ["no", "after"])] {
            let mut vars = EventWorld::default();
            vars.variables.set_int(SCOPE, 2_000_000, value);
            assert_eq!(messages_with(&branch, vars), expected, "V0 = {value}");
        }
    }

    #[test]
    fn conditions_compare_with_each_operator() {
        // One condition on V0 against 1 per operator code, with an else case.
        let branch = |operator: i32| {
            vec![
                command(111, &[0x11, 2_000_000, 1, operator]),
                command(401, &[1]),
                at(1, message("yes")),
                command(420, &[0]),
                at(1, message("no")),
                command(499, &[]),
            ]
        };
        let cases = [
            (0, [false, false, true]),
            (1, [false, true, true]),
            (2, [false, true, false]),
        ];
        let more = [
            (3, [true, true, false]),
            (4, [true, false, false]),
            (5, [true, false, true]),
        ];
        for (operator, expected) in cases.into_iter().chain(more) {
            for (value, &holds) in [0, 1, 2].iter().zip(&expected) {
                let mut vars = EventWorld::default();
                vars.variables.set_int(SCOPE, 2_000_000, *value);
                let got = messages_with(&branch(operator), vars);
                assert_eq!(
                    got,
                    [if holds { "yes" } else { "no" }],
                    "op {operator}, V0 = {value}"
                );
            }
        }
        // Both sides resolve references: V0 > V1.
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_000, 5);
        vars.variables.set_int(SCOPE, 2_000_001, 4);
        let compare = [
            command(111, &[1, 2_000_000, 2_000_001, 0]),
            command(401, &[1]),
            at(1, message("greater")),
            command(499, &[]),
        ];
        assert_eq!(messages_with(&compare, vars), ["greater"]);
        // Unknown operators never hold.
        assert_eq!(messages_with(&branch(9), EventWorld::default()), ["no"]);
    }

    #[test]
    fn nested_branches_skip_inner_bodies() {
        // Outer V0 == 0, inner V1 == 1; only the outer case runs fully.
        let commands = [
            command(111, &[0x11, 2_000_000, 0, 2]),
            command(401, &[1]),
            at(1, command(111, &[1, 2_000_001, 1, 2])),
            at(1, command(401, &[1])),
            at(2, message("inner")),
            at(1, command(499, &[])),
            at(1, message("outer")),
            command(420, &[0]),
            at(1, message("else")),
            command(499, &[]),
            message("end"),
        ];
        assert_eq!(
            messages_with(&commands, EventWorld::default()),
            ["outer", "end"]
        );
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_001, 1);
        assert_eq!(messages_with(&commands, vars), ["inner", "outer", "end"]);
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_000, 1);
        assert_eq!(messages_with(&commands, vars), ["else", "end"]);
    }

    /// A string condition on its own: case 1 says "yes", the else case
    /// "no".
    fn string_branch(header: i32, args: &[i32], literals: &[&str]) -> Vec<EventCommand> {
        let mut int_args = vec![header];
        int_args.extend_from_slice(args);
        vec![
            EventCommand {
                str_args: literals.iter().map(|s| WolfString::new(*s)).collect(),
                ..command(112, &int_args)
            },
            command(401, &[1]),
            at(1, message("yes")),
            command(420, &[0]),
            at(1, message("no")),
            command(499, &[]),
        ]
    }

    /// The world with string variable `S[0]` set to `text`.
    fn with_s0(text: &str) -> EventWorld {
        let mut world = EventWorld::default();
        world.variables.set_string(3_000_000, text);
        world
    }

    #[test]
    fn string_conditions_compare_with_each_operator() {
        // Operator in bits 28..32, `S[0]` against a literal.
        let test = |op: i32, literal: &str| {
            let branch = string_branch(0x11, &[(op << 28) | 3_000_000], &[literal]);
            messages_with(&branch, with_s0("Wolf RPG")) == ["yes"]
        };
        assert!(test(0, "Wolf RPG") && !test(0, "Wolf"));
        assert!(test(1, "Wolf") && !test(1, "Wolf RPG"));
        assert!(test(2, "f R") && !test(2, "wolf"));
        assert!(test(3, "Wolf") && !test(3, "RPG"));
        assert!(test(4, "Editor") && !test(4, "RPG"));
        assert!(test(5, "RPG") && !test(5, "Wolf"));
        // An empty literal is in every string (`find("")` is 0).
        assert!(test(2, "") && test(3, "") && test(5, "") && !test(4, ""));
    }

    #[test]
    fn string_conditions_run_the_first_case_that_holds() {
        // Sample Game CE 94 line 370: `C[7] != ""`, then `C[7] == ""`.
        let commands = [
            EventCommand {
                str_args: vec![WolfString::new(""), WolfString::new("")],
                ..command(112, &[2, 0x1000_0000 | 1_600_007, 1_600_007])
            },
            command(401, &[1]),
            at(1, message("named")),
            command(401, &[2]),
            at(1, message("unnamed")),
            command(499, &[]),
        ];
        let call = |name: &str| {
            let mut body = vec![EventCommand {
                str_args: vec![WolfString::new(name)],
                ..command(122, &[1_600_007, 0])
            }];
            body.extend(commands.iter().cloned());
            let mut world = world_with(vec![test_common_event(94, "ce", 0, 0, None, body)]);
            let mut interpreter = EventInterpreter::new();
            interpreter.start(SCOPE, &[command(210, &[500_094, 0])]);
            messages(&mut interpreter, &mut world)
        };
        assert_eq!(call("Wolfarl"), ["named"]);
        assert_eq!(call(""), ["unnamed"]);
        // Sample Game CE 80 line 28: `C[9] != ""` without else, in a map
        // event, whose `C[9]` reads as no string: skipped, no case runs.
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &string_branch(1, &[0x1000_0000 | 1_600_009], &[""]));
        let mut world = EventWorld::default();
        assert!(messages(&mut interpreter, &mut world).is_empty());
        assert_eq!(interpreter.take_unsupported().len(), 1);
        // Else flag: no condition holds.
        assert_eq!(
            messages_with(&string_branch(0x11, &[3_000_000], &["x"]), with_s0("y")),
            ["no"]
        );
        // Neither holds nor else: straight past the end.
        assert!(messages_with(&string_branch(1, &[3_000_000], &["x"]), with_s0("y")).is_empty());
    }

    #[test]
    fn string_conditions_expand_the_right_side_only() {
        let mut world = with_s0("\\v[0]");
        world.variables.set_int(SCOPE, 2_000_000, 7);
        world.variables.set_string(3_000_001, "\\v[0]");
        // The literal expands to "7"; `S[0]` is compared as it is.
        let literal = string_branch(0x11, &[3_000_000], &["\\v[0]"]);
        assert_eq!(messages_with(&literal, world.clone()), ["no"]);
        world.variables.set_string(3_000_000, "7");
        assert_eq!(messages_with(&literal, world.clone()), ["yes"]);
        // So is a right side read from a variable (bits 24..28 set, the
        // reference in `int_args[count + 1 + i]`).
        let variable = string_branch(0x11, &[0x0100_0000 | 3_000_000, 3_000_001], &[""]);
        assert_eq!(messages_with(&variable, world), ["yes"]);
    }

    /// `S[0] = text` tested by one operator-6 condition against `pattern`,
    /// with the else case.
    fn regex_holds(text: &str, pattern: &str) -> bool {
        let branch = string_branch(0x11, &[0x6000_0000 | 3_000_000], &[pattern]);
        messages_with(&branch, with_s0(text)) == ["yes"]
    }

    #[test]
    fn regex_string_conditions_match_the_whole_string() {
        // `std::regex_match` (`_Full` set): the whole left side.
        assert!(regex_holds("Wolf", "W.*") && !regex_holds("Wolf", "ol"));
        assert!(regex_holds("Wolf", "Wolf|RPG") && !regex_holds("Wolf RPG", "Wolf|RPG"));
        assert!(regex_holds("Wolf", "^Wolf$") && !regex_holds("Wolfarl", "^Wolf$"));
        // Character classes and counts.
        assert!(regex_holds("2024", r"\d+") && !regex_holds("20a4", r"\d+"));
        assert!(regex_holds("Wolf", "[A-Z][a-z]{3}") && !regex_holds("wolf", "[A-Z][a-z]{3}"));
        // Characters, not Shift-JIS bytes (`std::wregex` on widened text).
        assert!(regex_holds("ウルフ", ".{3}") && regex_holds("ウルフRPG", "ウルフ.*"));
        // An empty pattern matches only an empty string.
        assert!(regex_holds("", "") && !regex_holds("Wolf", ""));
    }

    #[test]
    fn invalid_regex_patterns_do_not_hold() {
        // `regex_error` is caught: the condition does not
        // hold and the next one is tested.
        for pattern in ["(Wolf", "Wolf)", "[W", "*W", r"W\"] {
            assert!(!regex_holds("Wolf", pattern), "{pattern}");
        }
        // Wrapping must not repair an unbalanced pattern.
        assert!(!regex_holds("a", "a)|(b"));
        // Not supported by the `regex` crate: does not hold either.
        assert!(!regex_holds("aa", r"(a)\1"));
        let mut next = string_branch(2, &[0x6000_0000 | 3_000_000, 3_000_000], &["(Wolf", "Wolf"]);
        next.insert(3, command(401, &[2]));
        next.insert(4, at(1, message("second")));
        assert_eq!(messages_with(&next, with_s0("Wolf")), ["second"]);
    }

    #[test]
    fn regex_patterns_expand_only_bracketed_values() {
        // `<<\v[0]>>` becomes V[0]; `\d` stays a class.
        let mut world = with_s0("37");
        world.variables.set_int(SCOPE, 2_000_000, 7);
        let literal = string_branch(0x11, &[0x6000_0000 | 3_000_000], &[r"\d<<\v[0]>>"]);
        assert_eq!(messages_with(&literal, world.clone()), ["yes"]);
        world.variables.set_string(3_000_000, "38");
        assert_eq!(messages_with(&literal, world.clone()), ["no"]);
        // A right side read from a string variable is read the same way.
        world.variables.set_string(3_000_001, r"3<<\v[0]>>");
        world.variables.set_string(3_000_000, "37");
        let variable = string_branch(0x11, &[0x6100_0000 | 3_000_000, 3_000_001], &[""]);
        assert_eq!(messages_with(&variable, world), ["yes"]);
    }

    #[test]
    fn string_operators_above_six_are_skipped() {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &string_branch(0x11, &[0x7000_0000 | 3_000_000], &["W"]),
        );
        let mut world = with_s0("Wolf");
        assert!(messages(&mut interpreter, &mut world).is_empty());
        let skipped = interpreter.take_unsupported();
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].opcode, 112);
    }

    /// Sample Game "Innkeeper": a message, then two choices; cancel acts as
    /// the second ("Do nothing", header `0x32`).
    fn innkeeper() -> Vec<EventCommand> {
        vec![
            message("Welcome!"),
            choices(0x32, &["Full recovery", "Do nothing"]),
            command(401, &[2]),
            at(1, message("A full recovery it is!")),
            command(401, &[3]),
            at(1, command(0, &[])),
            command(499, &[]),
            message("Bye"),
        ]
    }

    #[test]
    fn choices_open_with_the_message_before_them() {
        // the 101 sets the 102 after it up at once.
        let (mut interpreter, mut vars) = run(&innkeeper());
        let signal = interpreter.resume(NONE, &mut vars);
        assert_eq!(
            signal,
            Some(InterpreterSignal::ShowChoices {
                choices: vec!["Full recovery".to_owned(), "Do nothing".to_owned()],
                cancel: ChoiceCancel::AsChoice(1),
            })
        );
        assert_eq!(
            interpreter.message(),
            Some("Welcome!"),
            "shown with the choices"
        );
        assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
        assert_eq!(interpreter.resume(NONE, &mut vars), None);
        // The cursor wraps both ways.
        interpreter.resume(UP, &mut vars);
        assert_eq!(interpreter.choices().map(|p| p.cursor), Some(1));
        interpreter.resume(DOWN, &mut vars);
        assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
        let picked = interpreter.resume(ControlInput::CONFIRM, &mut vars);
        assert_eq!(picked, shown("A full recovery it is!"));
        assert!(interpreter.choices().is_none());
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("Bye")
        );
    }

    /// Runs the typewriter of the message above an open choice window to
    /// its end, as the runner's ticks do.
    fn finish_typing(interpreter: &mut EventInterpreter, world: &EventWorld) {
        for _ in 0..100 {
            if interpreter
                .shown_message()
                .is_none_or(crate::message::ShownMessage::is_complete)
            {
                return;
            }
            interpreter.answer_prompt(NONE, world);
        }
        panic!("the message does not finish typing");
    }

    #[test]
    fn the_choice_window_reads_no_keys_until_the_message_is_all_shown() {
        let (mut interpreter, mut world) = run(&innkeeper());
        interpreter.resume(NONE, &mut world);
        // "Welcome!" shows 4 characters a frame.
        assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
        assert_eq!(cursor(&interpreter), Some(0), "still typing");
        assert!(interpreter.choices().is_some());
        finish_typing(&mut interpreter, &world);
        assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
        assert_eq!(cursor(&interpreter), Some(1), "typed out");
        assert!(interpreter.answer_prompt(ControlInput::CONFIRM, &world));
        assert!(interpreter.choices().is_none());
        assert_eq!(interpreter.message(), None, "the answer closes it");
    }

    #[test]
    fn cancel_follows_the_prompt_rule() {
        // 0x32: cancel = the second choice.
        let (mut interpreter, mut vars) = run(&innkeeper());
        interpreter.resume(NONE, &mut vars);
        assert_eq!(interpreter.resume(CANCEL, &mut vars), shown("Bye"));

        // 0x02: cancel runs the 421 case (Sample Game "Yuichi").
        let branch = [
            choices(0x02, &["Give Tasty Bread", "Some other time"]),
            command(401, &[2]),
            at(1, message("Yaaay!")),
            command(401, &[3]),
            command(421, &[0]),
            at(1, message("cancelled")),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&branch);
        assert!(matches!(
            interpreter.resume(NONE, &mut vars),
            Some(InterpreterSignal::ShowChoices {
                cancel: ChoiceCancel::Branch,
                ..
            })
        ));
        assert_eq!(interpreter.resume(CANCEL, &mut vars), shown("cancelled"));

        // 0x13: cancel is ignored (Sample Game title menu).
        let menu = [
            choices(0x13, &["<C>Start", "<C>Continue", "<C>Quit"]),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&menu);
        interpreter.resume(NONE, &mut vars);
        let options = interpreter.choices().map(|p| p.options.clone());
        assert_eq!(
            options,
            Some(vec![
                "<C>Start".into(),
                "<C>Continue".into(),
                "<C>Quit".into()
            ])
        );
        assert_eq!(interpreter.resume(CANCEL, &mut vars), None);
        assert!(interpreter.choices().is_some());
    }

    /// `four` as the 4-dir wait code with key repeat, nothing pressed.
    fn four(direction: Direction) -> ControlInput {
        ControlInput {
            wait: WaitCodes {
                four: Some(direction),
                ..WaitCodes::NONE
            },
            ..NONE
        }
    }

    /// A choice over `options` opened with system variable 7 at `initial`:
    /// the cursor it opens on, and the variable afterwards.
    fn open_choice(initial: i32, options: &[&str]) -> (Option<usize>, i32) {
        let header = i32::try_from(options.len()).unwrap();
        let (mut interpreter, mut world) = run(&[choices(header, options)]);
        world.variables.system.insert(7, initial);
        interpreter.resume(NONE, &mut world);
        let cursor = interpreter.choices().map(|prompt| prompt.cursor);
        (cursor, world.variables.system_var(7))
    }

    #[test]
    fn system_variable_7_is_a_one_shot_initial_cursor() {
        // the cursor takes it and the slot goes back to 0.
        let three = ["NEW GAME", "CONTINUE", "GALLERY"];
        assert_eq!(open_choice(0, &three), (Some(0), 0));
        assert_eq!(open_choice(1, &three), (Some(1), 0));
        assert_eq!(open_choice(2, &three), (Some(2), 0));
        // Past the last option it sits on the last one, below 0 on the first.
        assert_eq!(open_choice(99, &three), (Some(2), 0));
        assert_eq!(open_choice(-5, &three), (Some(0), 0));
    }

    #[test]
    fn the_initial_cursor_skips_empty_choices_and_wraps() {
        // Blank choices are disabled options: the cursor moves on to the next
        // enabled one, wrapping, and counts only the shown choices.
        let gap = ["", "Two", "", "Four"];
        assert_eq!(open_choice(0, &gap).0, Some(0), "0 -> Two");
        assert_eq!(open_choice(1, &gap).0, Some(0));
        assert_eq!(open_choice(2, &gap).0, Some(1), "2 -> Four");
        assert_eq!(open_choice(3, &gap).0, Some(1));
        let trailing = ["One", "Two", ""];
        assert_eq!(open_choice(2, &trailing).0, Some(0), "2 wraps to One");
    }

    #[test]
    fn the_initial_cursor_is_consumed_even_without_a_shown_choice() {
        assert_eq!(open_choice(1, &["", ""]), (None, 0));
    }

    #[test]
    fn the_next_choice_opens_on_the_first_row_again() {
        let (mut interpreter, mut world) = run(&[
            choices(2, &["One", "Two"]),
            command(401, &[1]),
            command(499, &[]),
            choices(2, &["One", "Two"]),
        ]);
        world.variables.system.insert(7, 1);
        interpreter.resume(NONE, &mut world);
        assert_eq!(cursor(&interpreter), Some(1));
        // Confirming goes on into the second choice.
        interpreter.resume(ControlInput::CONFIRM, &mut world);
        assert_eq!(cursor(&interpreter), Some(0));
    }

    /// The innkeeper's prompt open, with SE list rows 0 / 1 for system
    /// variables `confirm`, `cursor` and `cancel` (17 / 18 / 19).
    fn innkeeper_prompt(sounds: [(u32, i32); 3]) -> (EventInterpreter, EventWorld) {
        let (mut interpreter, mut world) = run(&innkeeper());
        world.databases.system = Some(crate::test_support::test_system_database());
        for (n, row) in sounds {
            world.variables.system.insert(n, row);
        }
        interpreter.resume(NONE, &mut world);
        finish_typing(&mut interpreter, &world);
        assert!(interpreter.choices().is_some());
        (interpreter, world)
    }

    fn cursor(interpreter: &EventInterpreter) -> Option<usize> {
        interpreter.choices().map(|p| p.cursor)
    }

    fn sound_files(interpreter: &mut EventInterpreter) -> Vec<String> {
        interpreter
            .take_sounds()
            .into_iter()
            .map(|s| s.file)
            .collect()
    }

    #[test]
    fn choice_cursors_follow_the_repeating_4_dir_code() {
        // The cursor reads the repeating 4-dir code, which the
        // key repeat sets on the frames a held key repeats, not the raw
        // presses.
        let (mut interpreter, mut world) = run(&innkeeper());
        interpreter.resume(NONE, &mut world);
        finish_typing(&mut interpreter, &world);
        let repeated_down = four(Direction::Down);
        assert_eq!(interpreter.resume(repeated_down, &mut world), None);
        assert_eq!(cursor(&interpreter), Some(1));
        assert!(!interpreter.answer_prompt(repeated_down, &world));
        assert_eq!(cursor(&interpreter), Some(0), "wraps");
        assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
        assert_eq!(cursor(&interpreter), Some(1), "wraps back");
        // A press the code does not read moves nothing; left and right
        // neither.
        let raw_only = ControlInput {
            wait: WaitCodes::NONE,
            ..DOWN
        };
        assert!(!interpreter.answer_prompt(raw_only, &world));
        assert!(!interpreter.answer_prompt(four(Direction::Left), &world));
        assert_eq!(cursor(&interpreter), Some(1));
    }

    #[test]
    fn choice_cursors_keep_off_the_keys_command_126_disables() {
        // the "Key
        // Input" table gates up, down, confirm and cancel.
        let (mut interpreter, mut world) = run(&innkeeper());
        interpreter.resume(NONE, &mut world);
        finish_typing(&mut interpreter, &world);
        world.key_permissions.key_input.up = false;
        world.key_permissions.key_input.confirm = false;
        world.key_permissions.key_input.cancel = false;
        assert_eq!(interpreter.resume(UP, &mut world), None);
        assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
        assert_eq!(cursor(&interpreter), Some(0), "up is disabled");
        assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
        assert_eq!(cursor(&interpreter), Some(1), "down is not");
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert!(!interpreter.answer_prompt(CANCEL, &world));
        world.key_permissions.key_input.down = false;
        assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
        assert_eq!(cursor(&interpreter), Some(1));
        // Below version 3.63 the
        // window lets every key through.
        world.choice_ignores_key_input = true;
        assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
        assert_eq!(cursor(&interpreter), Some(0));
        assert!(interpreter.answer_prompt(ControlInput::CONFIRM, &world));
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            shown("A full recovery it is!")
        );
    }

    #[test]
    fn choices_play_the_sounds_of_system_variables_17_to_19() {
        // 18 on each move, 17 on confirm,
        // 19 on cancel: SE list rows, centered
        // on channel -1.
        let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
        assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
        let sounds = interpreter.take_sounds();
        assert_eq!(
            sounds,
            [SoundEffect {
                channel: -1,
                ..SoundEffect::from_percents("SystemFile/SE_Cursor.ogg".into(), 50, 120, 0.0)
            }]
        );
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut world),
            shown("Bye"),
            "\"Do nothing\" picked"
        );
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);

        let (mut interpreter, world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
        assert!(interpreter.answer_prompt(CANCEL, &world));
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);

        // A single choice still plays 18 when the cursor stays on it.
        let single = [choices(0x01, &["Only"]), command(499, &[])];
        let (mut interpreter, mut world) = run(&single);
        world.databases.system = Some(crate::test_support::test_system_database());
        world.variables.system.insert(18, 1);
        interpreter.resume(NONE, &mut world);
        assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
        assert_eq!(cursor(&interpreter), Some(0));
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);
    }

    #[test]
    fn choices_play_nothing_for_negative_or_missing_rows() {
        // 17..=19 start at -1, and a negative row
        // plays nothing; nor does a row the list lacks.
        let (mut interpreter, world) = innkeeper_prompt([(17, -1), (18, -5), (19, 9)]);
        assert_eq!(world.variables.system_var(17), -1);
        assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
        assert!(interpreter.answer_prompt(CANCEL, &world));
        assert!(interpreter.take_sounds().is_empty());
        let unset = VariableStore::default();
        assert_eq!([17, 18, 19].map(|n| unset.system_var(n)), [-1; 3]);
    }

    #[test]
    fn choices_move_before_confirm_and_cancel_wins_the_same_frame() {
        // up / down first, then confirm on the new
        // cursor, then cancel, which overrides a confirm of the same frame.
        let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 0)]);
        let down_and_confirm = ControlInput {
            wait: four(Direction::Down).wait,
            ..ControlInput::CONFIRM
        };
        assert!(interpreter.answer_prompt(down_and_confirm, &world));
        assert_eq!(
            sound_files(&mut interpreter),
            ["SystemFile/SE_Cursor.ogg", "SystemFile/SE_Enter.ogg"]
        );
        assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));

        let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
        let both = ControlInput::press(InputSnapshot {
            action: true,
            cancel: true,
            ..InputSnapshot::NONE
        });
        assert!(interpreter.answer_prompt(both, &world));
        assert_eq!(
            sound_files(&mut interpreter),
            ["SystemFile/SE_Enter.ogg", "SystemFile/SE_Cursor.ogg"]
        );
        // The cancel picks the second choice, "Do nothing".
        assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));
    }

    /// A pointer at `(x, y)` with the buttons pressed this tick.
    fn pointer(x: i32, y: i32, left: bool, right: bool) -> ControlInput {
        ControlInput::press(InputSnapshot {
            mouse: crate::input::MouseState {
                x,
                y,
                left,
                right,
                middle: false,
                wheel: 0,
                ..crate::input::MouseState::NONE
            },
            ..InputSnapshot::NONE
        })
    }

    /// Two rows 22 pixels apart, 16 tall: row 0 holds `y` 48..=68 at
    /// `x = 140`, row 1 holds 70..=90.
    fn two_rows() -> crate::choice_hit::ChoiceHitLayout {
        use crate::choice_hit::{ChoiceHitForm, ChoiceHitLayout, ChoiceHitRow};
        ChoiceHitLayout {
            form: ChoiceHitForm::Modern,
            x: 100,
            y: 50,
            width: 80,
            rows: (0..2)
                .map(|option| ChoiceHitRow {
                    option,
                    offset: 22 * i32::try_from(option).unwrap(),
                    height: 16,
                })
                .collect(),
        }
    }

    const ROW_0: (i32, i32) = (140, 58);
    const ROW_1: (i32, i32) = (140, 80);
    const OFF_ROWS: (i32, i32) = (10, 10);

    /// The innkeeper's prompt with the mouse allowed or not, the rows laid
    /// out, and the confirm sound `SE_Enter`, the cursor and cancel
    /// sounds `SE_Cursor`.
    fn mouse_prompt(allow: i32) -> (EventInterpreter, EventWorld) {
        let (interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
        world
            .variables
            .system
            .insert(crate::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, allow);
        world.choice_hit = Some(two_rows());
        (interpreter, world)
    }

    #[test]
    fn the_windows_ignore_the_mouse_while_system_variable_73_is_0() {
        let (mut interpreter, world) = mouse_prompt(0);
        assert_eq!(world.variables.system_var(73), 0, "the boot value");
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(0), "no hover");
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
        assert_eq!(cursor(&interpreter), Some(0));
        assert!(interpreter.take_sounds().is_empty());
    }

    #[test]
    fn hovering_a_row_moves_the_cursor_without_a_sound() {
        let (mut interpreter, world) = mouse_prompt(1);
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(1));
        assert!(interpreter.take_sounds().is_empty(), "a hover is silent");
        // Past every row the cursor stays where it was.
        assert!(!interpreter.answer_prompt(pointer(OFF_ROWS.0, OFF_ROWS.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(1));
        assert!(!interpreter.answer_prompt(pointer(ROW_0.0, ROW_0.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(0));
    }

    #[test]
    fn a_left_click_answers_the_hovered_row_with_the_confirm_sound() {
        let (mut interpreter, mut world) = mouse_prompt(1);
        assert!(interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));

        let (mut interpreter, mut world) = mouse_prompt(1);
        assert!(interpreter.answer_prompt(pointer(ROW_0.0, ROW_0.1, true, false), &world));
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            shown("A full recovery it is!")
        );
    }

    #[test]
    fn a_click_past_every_row_answers_the_current_row() {
        let (mut interpreter, mut world) = mouse_prompt(1);
        assert!(interpreter.answer_prompt(pointer(OFF_ROWS.0, OFF_ROWS.1, true, false), &world));
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            shown("A full recovery it is!"),
            "the cursor was on the first row"
        );
    }

    #[test]
    fn a_right_click_takes_the_cancel_case_with_the_cancel_sound() {
        let (mut interpreter, mut world) = mouse_prompt(1);
        assert!(interpreter.answer_prompt(pointer(ROW_0.0, ROW_0.1, false, true), &world));
        // The hover moved the cursor, silently; the sound is 19's.
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);
        // The innkeeper's cancel picks "Do nothing".
        assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));
    }

    #[test]
    fn a_right_click_does_nothing_without_a_cancel_case() {
        let prompt = [choices(0x12, &["One", "Two"]), command(499, &[])];
        let (mut interpreter, mut world) = run(&prompt);
        world.databases.system = Some(crate::test_support::test_system_database());
        world.variables.system.insert(19, 1);
        world.variables.system.insert(73, 1);
        world.choice_hit = Some(two_rows());
        interpreter.resume(NONE, &mut world);
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
        assert!(interpreter.take_sounds().is_empty());
        assert_eq!(cursor(&interpreter), Some(1), "the hover still moved it");
    }

    #[test]
    fn a_row_without_height_is_never_hovered() {
        let (mut interpreter, mut world) = mouse_prompt(1);
        if let Some(layout) = &mut world.choice_hit {
            layout.rows[1].height = 0;
        }
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(0));
    }

    #[test]
    fn without_a_layout_the_mouse_cannot_hover() {
        let (mut interpreter, mut world) = mouse_prompt(1);
        world.choice_hit = None;
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(0));
    }

    #[test]
    fn the_mouse_permission_gates_the_clicks_from_version_363() {
        let (mut interpreter, mut world) = mouse_prompt(1);
        world.key_permissions.key_input.mouse = false;
        // Hovering is not a click.
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
        assert_eq!(cursor(&interpreter), Some(1));
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
        assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
        assert!(interpreter.take_sounds().is_empty());
        // Below version 363 the table is not read.
        world.choice_ignores_key_input = true;
        assert!(interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
        assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
        // And with the permission on, 363 answers.
        let (mut interpreter, mut world) = mouse_prompt(1);
        world.choice_ignores_key_input = false;
        assert!(interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
    }

    #[test]
    fn a_left_click_releases_a_bang_hold_and_closes_a_shown_message() {
        let (mut interpreter, mut world) = run(&[message("Wait\\!for it")]);
        interpreter.resume(NONE, &mut world);
        for _ in 0..40 {
            interpreter.answer_prompt(NONE, &world);
        }
        let held = |interpreter: &EventInterpreter| {
            interpreter
                .shown_message()
                .is_some_and(|m| m.awaits_confirm())
        };
        assert!(held(&interpreter), "the `\\!` holds the text");
        // Variable 73 at 0: the click is not read.
        assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
        assert!(held(&interpreter));
        world.variables.system.insert(73, 1);
        // The right click is not read by the message window; the left click
        // needs no hit test.
        assert!(!interpreter.answer_prompt(pointer(3, 4, false, true), &world));
        assert!(held(&interpreter));
        assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
        assert!(!held(&interpreter), "released");
        finish_typing(&mut interpreter, &world);
        assert!(!interpreter.answer_prompt(pointer(3, 4, false, true), &world));
        world.variables.system.insert(73, 0);
        assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
        world.variables.system.insert(73, 1);
        assert!(interpreter.answer_prompt(pointer(3, 4, true, false), &world));
        assert_eq!(interpreter.shown_message(), None, "closed");
    }

    #[test]
    fn a_click_releases_a_bang_hold_above_the_choices() {
        let commands = [
            message("Pick\\!one of the two choices below, please"),
            choices(0x12, &["One", "Two"]),
        ];
        let (mut interpreter, mut world) = run(&commands);
        world.variables.system.insert(73, 1);
        interpreter.resume(NONE, &mut world);
        for _ in 0..40 {
            interpreter.answer_prompt(NONE, &world);
        }
        assert!(interpreter.shown_message().unwrap().awaits_confirm());
        assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
        assert!(!interpreter.shown_message().unwrap().awaits_confirm());
        assert!(interpreter.choices().is_some(), "the click did not answer");
    }

    #[test]
    fn choices_keep_their_alignment_tags() {
        // The Title menu's "<C>Start" rows: the window places a row
        // by its tag, so the choice keeps it; left is the default and stays
        // untagged. A tag over blank text is still blank.
        let prompt = [
            choices(0x04, &["<C>Start", "<R>Quit", "<L>Load", "<C>"]),
            command(401, &[2]),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&prompt);
        interpreter.resume(NONE, &mut vars);
        let options = interpreter.choices().map(|p| p.options.clone());
        assert_eq!(
            options,
            Some(vec![
                "<C>Start".to_owned(),
                "<R>Quit".to_owned(),
                "Load".to_owned()
            ])
        );
    }

    #[test]
    fn choices_keep_their_color_codes_beside_the_plain_text() {
        // a v2.x Wolf game's title: the third row is `\c[\self[6]]GALLERY`, self variable 6 set from the
        // gallery flag. The text shown is the plain word; the color is kept for the window, from
        // the character the code stands before.
        let prompt = [
            choices(
                0x03,
                &["<C>Start", "\\c[2]<C>Load", "\\c[\\self[6]]GALLERY"],
            ),
            command(401, &[2]),
            command(401, &[3]),
            command(401, &[4]),
            command(499, &[]),
        ];
        let open = |flag: i32| {
            let (mut interpreter, mut vars) = run(&prompt);
            vars.variables.set_int(SCOPE, 1_100_006, flag);
            interpreter.resume(NONE, &mut vars);
            interpreter.choices().cloned().unwrap()
        };
        for flag in [0, 5] {
            let shown = open(flag);
            assert_eq!(shown.options, ["<C>Start", "<C>Load", "GALLERY"]);
            assert_eq!(shown.colors[0], []);
            assert_eq!(shown.colors[1], [ChoiceColor { from: 0, row: 2 }]);
            assert_eq!(shown.colors[2], [ChoiceColor { from: 0, row: flag }]);
        }
    }

    #[test]
    fn a_color_code_in_the_middle_of_a_choice_starts_at_the_next_character() {
        let prompt = [choices(0x01, &["ab\\c[3]cd\\c[0]e"]), command(499, &[])];
        let (mut interpreter, mut vars) = run(&prompt);
        interpreter.resume(NONE, &mut vars);
        let shown = interpreter.choices().unwrap();
        assert_eq!(shown.options, ["abcde"]);
        assert_eq!(
            shown.colors[0],
            [
                ChoiceColor { from: 2, row: 3 },
                ChoiceColor { from: 4, row: 0 }
            ]
        );
    }

    #[test]
    fn a_choice_is_resolved_when_it_opens_not_when_a_variable_changes() {
        // As the message window's text: the choice command keeps its text as written, the prompt
        // its values as they were when it opened.
        let prompt = [choices(0x01, &["\\c[\\self[6]]x"]), command(499, &[])];
        let (mut interpreter, mut vars) = run(&prompt);
        vars.variables.set_int(SCOPE, 1_100_006, 4);
        interpreter.resume(NONE, &mut vars);
        vars.variables.set_int(SCOPE, 1_100_006, 9);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(
            interpreter.choices().unwrap().colors[0],
            [ChoiceColor { from: 0, row: 4 }]
        );
    }

    #[test]
    fn blank_choices_are_hidden() {
        // Sample Game "Cook (Bakery)": choice 0 is "\s[0]", blank once learned.
        let prompt = [
            choices(0x02, &["\\s[0]", "I'll have it to go"]),
            command(401, &[2]),
            at(1, message("eat here")),
            command(401, &[3]),
            at(1, message("to go")),
            command(421, &[0]),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&prompt);
        interpreter.resume(NONE, &mut vars);
        let options = interpreter.choices().map(|p| p.options.clone());
        assert_eq!(options, Some(vec!["I'll have it to go".to_owned()]));
        // The one shown keeps its own case.
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("to go")
        );

        let mut vars = EventWorld::default();
        vars.variables.set_string(3_000_000, "Eat here");
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &prompt);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(interpreter.choices().map(|p| p.options.len()), Some(2));
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("eat here")
        );

        // All blank: the prompt is skipped.
        let empty = [
            choices(0x01, &[""]),
            command(401, &[2]),
            at(1, message("x")),
            command(499, &[]),
        ];
        assert_eq!(
            messages_with(&empty, EventWorld::default()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn start_replaces_the_running_event() {
        let (mut interpreter, mut vars) = run(&[message("one")]);
        interpreter.resume(NONE, &mut vars);
        let other = EventScope {
            event_id: 2,
            ..SCOPE
        };
        interpreter.start(other, &[message("two")]);
        assert_eq!(
            (interpreter.event_id(), interpreter.message()),
            (Some(2), None)
        );
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("two"));
    }

    // ---- loops -------------------------------------------------------------

    /// `V[n] += by`.
    fn add(n: i32, by: i32) -> EventCommand {
        command(121, &[2_000_000 + n, by, 0, 0x100])
    }

    fn v(world: &EventWorld, n: i32) -> i32 {
        world.variables.get_int(SCOPE, 2_000_000 + n)
    }

    /// Runs `commands` without input until they complete; returns the world.
    fn run_to_end(commands: &[EventCommand], mut world: EventWorld) -> EventWorld {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        for _ in 0..1_000 {
            if interpreter.resume(NONE, &mut world) == Some(InterpreterSignal::Completed) {
                return world;
            }
        }
        panic!("event did not finish");
    }

    #[test]
    fn go_to_loop_start_ends_the_pass() {
        // CE 163 "Get Enemy/Ally Target": skip the targets coded -1.
        let at = |depth: u8, mut c: EventCommand| {
            c.branch_depth = depth;
            c
        };
        let commands = [
            command(179, &[3]),
            at(1, command(121, &[2_000_001, 1, 0, 0x100])),
            at(1, command(111, &[1, 2_000_001, 2, 1])),
            at(1, command(401, &[1])),
            at(2, command(176, &[])),
            at(1, command(499, &[])),
            at(1, command(121, &[2_000_002, 1, 0, 0x100])),
            command(498, &[]),
            command(176, &[]),
            command(121, &[2_000_003, 1, 0, 0x100]),
        ];
        let world = run_to_end(&commands, EventWorld::default());
        let v = |n: i32| world.variables.get_int(SCOPE, 2_000_000 + n);
        // Passes 2 and 3 skip their tail; the last one leaves the loop.
        assert_eq!((v(1), v(2), v(3)), (3, 1, 1));
    }

    #[test]
    fn counted_loops_repeat_their_body() {
        // Sample Game "Change Members" loops 179 over the party size.
        let commands = [
            command(179, &[3]),
            at(1, add(0, 1)),
            command(498, &[]),
            add(1, 1),
        ];
        let world = run_to_end(&commands, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 1));
        // The count resolves as a reference; 0 or less skips the body.
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_005, 4);
        let by_variable = [
            command(179, &[2_000_005]),
            at(1, add(0, 1)),
            command(498, &[]),
        ];
        assert_eq!(v(&run_to_end(&by_variable, world), 0), 4);
        for count in [0, -2] {
            let skipped = [
                command(179, &[count]),
                at(1, add(0, 1)),
                command(498, &[]),
                add(1, 1),
            ];
            let world = run_to_end(&skipped, EventWorld::default());
            assert_eq!((v(&world, 0), v(&world, 1)), (0, 1), "count {count}");
        }
    }

    #[test]
    fn breaks_leave_the_innermost_loop() {
        // 170 forever: V0 += 1; if V0 >= 3, break (171 from inside a branch).
        let forever = [
            command(170, &[]),
            at(1, add(0, 1)),
            at(1, command(111, &[1, 2_000_000, 3, 1])),
            at(1, command(401, &[1])),
            at(2, command(171, &[])),
            at(1, command(499, &[])),
            command(498, &[]),
            add(1, 1),
        ];
        let world = run_to_end(&forever, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 1));
        // Nested: the inner loop breaks after one pass of 2, the outer runs 3.
        let nested = [
            command(179, &[3]),
            at(1, command(179, &[2])),
            at(2, add(0, 1)),
            at(2, command(171, &[])),
            at(1, command(498, &[])),
            at(1, add(1, 1)),
            command(498, &[]),
        ];
        let world = run_to_end(&nested, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 3));
    }

    #[test]
    fn endless_loops_yield_to_the_host() {
        let spin = [command(170, &[]), at(1, add(0, 1)), command(498, &[])];
        let (mut interpreter, mut world) = run(&spin);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert!(interpreter.is_running());
        // 100,000 commands per resume: the body's add and the loop end.
        let after_one = v(&world, 0);
        assert_eq!(
            after_one,
            i32::try_from(MAX_COMMANDS_PER_RESUME / 2).unwrap()
        );
        interpreter.resume(NONE, &mut world);
        assert_eq!(v(&world, 0), 2 * after_one);
    }

    #[test]
    fn waits_pause_for_ticks() {
        let (mut interpreter, mut world) = run(&[command(180, &[3]), message("done")]);
        for tick in 0..3 {
            assert_eq!(interpreter.resume(NONE, &mut world), None, "tick {tick}");
        }
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        // A wait of 0 still ends the frame, and holds no longer.
        let (mut interpreter, mut world) = run(&[command(180, &[0]), message("now")]);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("now"));
    }

    #[test]
    fn a_loop_with_a_wait_of_0_runs_once_a_frame() {
        // A footstep loop `Loop { SE; Wait 0 }` played its sound 50,000 times a
        // frame before the wait ended the frame.
        let body = [
            command(170, &[]),
            at(1, add(0, 1)),
            at(1, command(180, &[0])),
            command(498, &[]),
        ];
        let (mut interpreter, mut world) = run(&body);
        for frame in 1..=3 {
            assert_eq!(interpreter.resume(NONE, &mut world), None);
            assert_eq!(v(&world, 0), frame, "frame {frame}");
        }
    }

    #[test]
    fn waits_count_down_by_the_frame_step() {
        // Game.exe subtracts the frame step; at 30 frames a second (a step
        // of 2) a wait of 3 or 4 holds 2 ticks.
        for frames in [3, 4] {
            let (mut interpreter, mut world) = run(&[command(180, &[frames]), message("done")]);
            world.frame_step = 2;
            for tick in 0..2 {
                assert_eq!(interpreter.resume(NONE, &mut world), None, "tick {tick}");
            }
            assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        }
        // At 15 (a step of 4), a wait of 5 holds 2.
        let (mut interpreter, mut world) = run(&[command(180, &[5]), message("done")]);
        world.frame_step = 4;
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
    }

    #[test]
    fn sounds_are_decoded_and_queued_for_the_host() {
        let sound = |args: &[i32], file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, args)
        };
        let commands = [
            // Sample Game "Yuichi": a file at 100 % / 100 %.
            sound(&[0x0200_0020, 0, 0, 0, 100, 100], "SE/System_Get2_wolf.ogg"),
            // "Explosion sound": 60 % volume, 70 % pitch.
            sound(
                &[0x0200_0020, 0, 0, 0, 60, 70, 0],
                "SE/Effect_Bomb1_panop.ogg",
            ),
            // SE list row 1 (50 % / 120 %) in header bits 8..24, pan from
            // Self 0 as "Panning Parrot" does (its row is 0).
            sound(&[0x120, 0, 0, 0, 0, 0, 0, 1_100_000], ""),
            // Source 1: the row from `int_args[2]` (`V[0]` = 1).
            sound(&[0x0100_0020, 9, 2_000_000, 0], ""),
            // An empty file name, a BGM command and a stop are not sounds.
            sound(&[0x0200_0020, 0, 0, 0, 100, 100], ""),
            sound(&[0x0200_0000, 10, 0, 0, 100, 100, 0], "BGM/x.mid"),
            sound(&[0x00ff_ff00, 10, 0, 0], ""),
            // An SE list row that does not exist.
            sound(&[0x920, 0, 0, 0, 0, 0, 0, 0], ""),
        ];
        let (mut interpreter, mut world) = run(&commands);
        world.databases.system = Some(crate::test_support::test_system_database());
        world.variables.set_int(SCOPE, 1_100_000, -255);
        world.variables.set_int(SCOPE, 2_000_000, 1);
        interpreter.resume(NONE, &mut world);
        let gain = |percent| crate::audio::volume_gain(percent, 2.0);
        let effect = |file: &str, volume, pitch, pan, delay| SoundEffect {
            file: file.to_owned(),
            volume,
            pitch,
            pan,
            delay,
            channel: 0,
        };
        assert_eq!(
            interpreter.take_sounds(),
            [
                effect("SE/System_Get2_wolf.ogg", 1.0, 1.0, 0.0, 0),
                effect("SE/Effect_Bomb1_panop.ogg", gain(60), 0.7, 0.0, 0),
                effect("SystemFile/SE_Cursor.ogg", gain(50), 1.2, -1.0, 0),
                // `int_args[1]` is a sound effect's delay.
                effect("SystemFile/SE_Cursor.ogg", gain(50), 1.2, 0.0, 9),
            ]
        );
        assert!(interpreter.take_sounds().is_empty());
    }

    #[test]
    fn bgm_commands_play_rows_and_files_and_stop() {
        let music = |int_args: &[i32], file: &str| {
            let mut world = EventWorld::default();
            world.databases.system = Some(crate::test_support::test_system_database());
            world.variables.set_int(SCOPE, 2_000_000, 0);
            world.variables.set_int(SCOPE, 2_000_001, 80);
            world
                .variables
                .set_string(3_000_000, "BGM/Dungeon02_Koya.mid");
            let command = EventCommand {
                str_args: vec![WolfString::new(file)],
                ..command(140, int_args)
            };
            let world = run_to_end(&[command], world);
            let file33 = world.variables.system_string(33).to_owned();
            let change = world.audio_requests.into_iter().find_map(|r| match r {
                AudioRequest::Bgm(change) => Some(change),
                _ => None,
            });
            (change, world.playing_bgm, file33)
        };
        let play = |file: &str, volume, pitch, fade| {
            Some(BgmChange::Play {
                file: file.to_owned(),
                volume,
                pitch,
                fade,
                start: 0,
                loop_start: 0,
                pan: 0,
            })
        };
        // Source 0: row 1 in header bits 8..24 (SampleMapA event 13).
        assert_eq!(
            music(&[0x100, 10, 0, 0], ""),
            (
                play("BGM/Battle.ogg", 110, 90, 10),
                Some(1),
                "BGM/Battle.ogg".into()
            )
        );
        // Source 1: the row from `int_args[2]` (CE 188 line 31, `V[0]` = 0).
        assert_eq!(
            music(&[0x0100_0000, 0, 2_000_000, 0], ""),
            (
                play("BGM/Town.ogg", 80, 100, 0),
                Some(0),
                "BGM/Town.ogg".into()
            )
        );
        // Source 2: a file by name (CE 188 line 238), not a list row.
        assert_eq!(
            music(&[0x0200_0000, 0, 0, 0, 2_000_001, 100, 0], "\\s[0]"),
            (
                play("BGM/Dungeon02_Koya.mid", 80, 100, 0),
                None,
                "BGM/Dungeon02_Koya.mid".into()
            )
        );
        // Row 0xFFFF is -1: stop.
        assert_eq!(
            music(&[0x00FF_FF00, 10, 0, 0], ""),
            (Some(BgmChange::Stop { fade: 10 }), None, String::new())
        );
        // A row the list does not have is skipped; BGS is not a BGM.
        assert_eq!(music(&[0x900, 0, 0, 0], "").0, None);
        assert_eq!(music(&[0x110, 0, 0, 0], "").0, None);
    }

    #[test]
    fn screen_tone_commands_change_the_tone_and_run_on() {
        // Sample Game Dungeon event 3: 30 %, 30 %, 40 % over 15 frames.
        // Game.exe returns 1 on every path: the event goes on.
        let commands = [command(151, &[0x0028_1E1E, 15]), message("after")];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        for _ in 0..17 {
            world.screen_tone.tick();
        }
        assert_eq!(world.screen_tone.offsets(), [-178, -178, -153]);
        // Colors from variables (`V[0..3]`), frames 0.
        let mut world = EventWorld::default();
        for (n, value) in [(0, 0), (1, 100), (2, 150)] {
            world.variables.set_int(SCOPE, 2_000_000 + n, value);
        }
        let colors = command(151, &[0, 0, 2_000_000, 2_000_001, 2_000_002]);
        let mut world = run_to_end(&[colors], world);
        world.screen_tone.tick();
        world.screen_tone.tick();
        assert_eq!(world.screen_tone.offsets(), [-255, 0, 127]);
        // Bit 24 flashes (SampleMapA event 1 "Innkeeper" line 4), leaving
        // the tone, and runs on too.
        let commands = [command(151, &[0x0196_C896, 20]), message("after")];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        assert!(interpreter.take_unsupported().is_empty());
        let mut flashed = ScreenTone::default();
        flashed.flash([150, 200, 150], 20);
        assert_eq!(world.screen_tone, flashed);
        // Its colors may be references as well.
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_000, 40);
        let flash = command(151, &[0x0100_0000, 2_000_000, 100, 0, 50]);
        let world = run_to_end(&[flash], world);
        let mut flashed = ScreenTone::default();
        flashed.flash([100, 0, 50], 40);
        assert_eq!(world.screen_tone, flashed);
    }

    #[test]
    fn party_commands_set_the_sprites() {
        // CE 80 "Update Party Sprites": erase all (line 12), then insert
        // each member's sprite `C[9]` at `C[10]` (line 30); here `S[0]` at
        // `V[0]`.
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_000, 1);
        world
            .variables
            .set_string(3_000_000, "CharaChip/Special_Wolfarl.png");
        world.party.insert(1, "CharaChip/Old.png");
        let literal = EventCommand {
            str_args: vec![WolfString::new("CharaChip/Follower.png")],
            ..command(270, &[1, 2])
        };
        let commands = [
            command(270, &[20]),
            command(270, &[0x101, 2_000_000, 3_000_000]),
            literal,
            // CE 39: warp the followers to the leader.
            command(270, &[36]),
            // "Save Party Members" (party operation 7) keeps the slots.
            command(270, &[0x74]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        // Game.exe returns 1: all of them run in one turn.
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(world.party.leader(), "CharaChip/Special_Wolfarl.png");
        assert_eq!(world.party.sprite(1), "CharaChip/Follower.png");
        assert_eq!(world.party.sprite(2), "");
        assert_eq!(interpreter.take_unsupported(), []);
    }

    #[test]
    fn party_operation_2_asks_the_hero_to_warp_the_followers() {
        // CE 39: "Warp All Followers to Leader", header `0x24`.
        let mut world = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(270, &[0x24])]);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(interpreter.take_unsupported(), []);
        let changes: Vec<_> = world
            .character_changes
            .iter()
            .map(|request| (request.target, request.change.clone()))
            .collect();
        assert_eq!(
            changes,
            [(RouteTarget::Hero, CharacterChange::WarpFollowers)]
        );
    }

    #[test]
    fn party_operations_3_4_9_and_10_ask_the_hero_to_switch_synchro_and_following() {
        // Game.exe: headers `0x34` / `0x44` set the synchro flag,
        // `0x94` / `0xa4` the following flag.
        let mut world = EventWorld::default();
        let commands = [0x34, 0x44, 0x94, 0xa4].map(|header| command(270, &[header]));
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(interpreter.take_unsupported(), []);
        let changes: Vec<_> = world
            .character_changes
            .iter()
            .map(|request| (request.target, request.change.clone()))
            .collect();
        assert_eq!(
            changes,
            [
                (RouteTarget::Hero, CharacterChange::PartySynchro(true)),
                (RouteTarget::Hero, CharacterChange::PartySynchro(false)),
                (RouteTarget::Hero, CharacterChange::PartyFollowing(true)),
                (RouteTarget::Hero, CharacterChange::PartyFollowing(false)),
            ]
        );
    }

    #[test]
    fn route_targets_minus_3_to_minus_7_name_the_followers() {
        // Game.exe: `-3` is follower 0, `-7` follower 4, `-8`
        // nothing.
        let running = EventScope {
            map_id: 1,
            event_id: 4,
        };
        for (id, follower) in [(-3, 0), (-4, 1), (-5, 2), (-6, 3), (-7, 4)] {
            assert_eq!(
                route_target(id, running),
                Some(RouteTarget::Follower(follower)),
                "{id}"
            );
        }
        assert_eq!(route_target(-8, running), None);
        assert_eq!(route_target(i32::MIN, running), None);
        assert_eq!(route_target(-2, running), Some(RouteTarget::Hero));
    }

    #[test]
    fn party_operations_5_to_8_make_transparent_opaque_save_and_load() {
        // The v2 game: headers `0x54`,
        // `0x64`, `0x74` and `0x84`.
        let mut world = EventWorld::default();
        world.party.insert(1, "CharaChip/Hero.png");
        world.party.insert(2, "CharaChip/Friend.png");
        let commands = [
            command(270, &[0x54]),
            command(270, &[0x74]),
            command(270, &[0x14]),
            command(270, &[0x64]),
            command(270, &[0x84]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(interpreter.take_unsupported(), []);
        let changes: Vec<_> = world
            .character_changes
            .iter()
            .map(|request| (request.target, request.change.clone()))
            .collect();
        assert_eq!(
            changes,
            [
                (RouteTarget::Hero, CharacterChange::Opacity(0)),
                (RouteTarget::Hero, CharacterChange::Opacity(255)),
            ]
        );
        // Erased in between, restored by the load.
        assert_eq!(world.party.leader(), "CharaChip/Hero.png");
        assert_eq!(world.party.sprite(1), "CharaChip/Friend.png");
    }

    #[test]
    fn party_remove_replace_and_remove_by_sprite() {
        // The v2 game (handler): 0 empties the slot at
        // the position, 2 sets it without moving the others (`[2, 1]` swaps
        // the hero's sheet all over the game), 3 empties every slot holding
        // the sprite; the follower operations 3..=6, 9 and 10 change nothing
        // here.
        let mut world = EventWorld::default();
        for (position, file) in [(1, "C.png"), (1, "B.png"), (1, "A.png")] {
            world.party.insert(position, file);
        }
        let sprite = |n: i32, file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(270, &[n, 1])
        };
        let commands = [
            sprite(2, "Run.png"),
            command(270, &[0, 2]),
            EventCommand {
                str_args: vec![WolfString::new("C.png")],
                ..command(270, &[3])
            },
            command(270, &[0x54]),
            command(270, &[0x64]),
            command(270, &[0x34]),
            command(270, &[0x44]),
            command(270, &[0x94]),
            command(270, &[0xA4]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(interpreter.take_unsupported(), []);
        let slots: Vec<&str> = (0..6).map(|i| world.party.sprite(i)).collect();
        assert_eq!(slots, ["Run.png", "", "", "", "", ""]);
        // A position outside 1..=6 is passed over.
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(270, &[0, 7])]);
        interpreter.resume(NONE, &mut world);
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    #[test]
    fn transition_commands_keep_the_settings_and_run_on() {
        // Sample Game CE 48 line 162: no image, 10 frames, "(Wait)".
        // Game.exe stores them and returns 1.
        let commands = [command(160, &[-1, 0x0001_000A]), message("after")];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        let expected = Transition {
            image: None,
            frames: 10,
            wait: true,
        };
        assert_eq!(world.transition, expected);
        // A third argument gives the frames from a variable; the kind is
        // read as written; -2 keeps the settings.
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_000, 25);
        let world = run_to_end(&[command(160, &[4, 7, 2_000_000])], world);
        assert_eq!(
            world.transition,
            Transition {
                image: Some(4),
                frames: 25,
                wait: false
            }
        );
        let world = run_to_end(&[command(160, &[-2, 0x0001_0003])], world);
        assert_eq!(world.transition.frames, 25);
        // One argument is not a form Game.exe writes.
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(160, &[-1])]);
        interpreter.resume(NONE, &mut EventWorld::default());
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    #[test]
    fn move_routes_name_their_character_and_run_on() {
        // Sample Game CE 48 line 163: the hero's move speed set to 3, Skip.
        let speed = move_route(-2, 0x02, &[(29, &[3])]);
        let commands = [
            speed.clone(),
            move_route(-1, 0x02, &[(26, &[])]),
            move_route(5, 0x01, &[]),
            // A follower and no character: nothing.
            move_route(-3, 0x02, &[]),
            move_route(-8, 0x02, &[]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        let mut world = EventWorld::default();
        // Game.exe returns 1: all of them run in one turn.
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        let targets: Vec<_> = world.move_routes.iter().map(|m| m.target).collect();
        assert_eq!(
            targets,
            [
                RouteTarget::Hero,
                RouteTarget::Event(7),
                RouteTarget::Event(5),
                RouteTarget::Follower(0),
            ]
        );
        assert_eq!(Some(&world.move_routes[0].route), speed.route.as_ref());
        // "This event" in a triggered common event names no map event.
        let mut interpreter = EventInterpreter::new();
        let trigger = EventScope {
            map_id: 1,
            event_id: NO_MAP_EVENT,
        };
        interpreter.start(trigger, &[move_route(-1, 0x02, &[])]);
        let mut world = EventWorld::default();
        interpreter.resume(NONE, &mut world);
        assert_eq!(world.move_routes, []);
        // A 201 without its route is skipped.
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(201, &[-2])]);
        interpreter.resume(NONE, &mut EventWorld::default());
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    #[test]
    fn move_routes_with_wait_hold_the_event_until_they_end() {
        // The route is given and the next command's check holds the event.
        let commands = [move_route(3, 0x04, &[(19, &[])]), message("after")];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(world.move_routes.len(), 1);
        assert_eq!(interpreter.resume(NONE, &mut world), None, "not applied");
        // The runner applied it and the route runs.
        world.move_routes.clear();
        world.routes_running = vec![RouteTarget::Event(3)];
        assert_eq!(interpreter.resume(NONE, &mut world), None, "running");
        world.routes_running = vec![RouteTarget::Hero];
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        // Without the flag the event goes on in the same turn.
        let commands = [move_route(3, 0x02, &[(19, &[])]), message("after")];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    }

    #[test]
    fn wait_for_move_routes_holds_the_event_until_none_runs() {
        // TitleMap event 0 lines 62-63: a hero route, then 202.
        let commands = [
            move_route(-2, 0x02, &[(22, &[]), (21, &[0, 0])]),
            command(202, &[]),
            message("after"),
        ];
        let (mut interpreter, mut world) = run(&commands);
        // 201 and 202 run in one turn; 202's flag holds the event at the
        // next command's check.
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(world.move_routes.len(), 1, "201 ran");
        assert_eq!(interpreter.resume(NONE, &mut world), None, "not applied");
        // Applied: any character's forced route holds it, not only the
        // one given by this event.
        world.move_routes.clear();
        world.routes_running = vec![RouteTarget::Hero];
        assert_eq!(interpreter.resume(NONE, &mut world), None, "running");
        world.routes_running = vec![RouteTarget::Event(9)];
        assert_eq!(interpreter.resume(NONE, &mut world), None, "another one");
        world.routes_running.clear();
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        // With no route at all the event goes on in the same turn.
        let (mut interpreter, mut world) = run(&[command(202, &[]), message("after")]);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        assert_eq!(interpreter.take_unsupported(), []);
    }

    /// `Save/System.sav` holding `V[0] = 4` and `S[0] = "Slot 4"`; the
    /// names of the files read are logged.
    struct SystemSav(std::cell::RefCell<Vec<String>>);

    impl crate::save::SaveFiles for SystemSav {
        fn read(&self, file: &str) -> Option<Vec<u8>> {
            self.0.borrow_mut().push(file.to_owned());
            let mut data = SaveData::default();
            data.variables.globals.insert(0, 4);
            data.variables.strings.insert(0, "Slot 4".to_owned());
            (file == "Save/System.sav").then(|| data.to_bytes())
        }

        fn write(&self, _file: &str, _bytes: &[u8]) -> bool {
            false
        }
    }

    /// Sample Game CE 48 lines 18-20, with `C[5]` / `C[20]` as `S[5]` /
    /// `V[20]`: the last-used save slot from `System.sav`'s `V[0]` into
    /// system variable 25.
    fn last_used_slot() -> [EventCommand; 3] {
        let name = EventCommand {
            str_args: vec![WolfString::new("Save/System.sav")],
            ..command(122, &[3_000_005, 0])
        };
        [
            name,
            command(221, &[2_000_020, 3_000_005, 2_000_000, 0]),
            command(121, &[9_000_025, 2_000_020, 0, 0]),
        ]
    }

    #[test]
    fn save_reads_of_missing_files_store_zero() {
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_020, 99);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &last_used_slot());
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed),
            "221 does not end the turn"
        );
        assert_eq!(v(&world, 20), 0);
        assert_eq!(world.variables.get_int(SCOPE, 9_000_025), 0);
        assert_eq!(interpreter.take_unsupported(), []);
    }

    #[test]
    fn save_reads_take_numbers_strings_and_slots() {
        let files = Rc::new(SystemSav(std::cell::RefCell::default()));
        let mut world = EventWorld {
            saves: Saves::new(files.clone()),
            ..EventWorld::default()
        };
        world = run_to_end(&last_used_slot(), world);
        assert_eq!(world.variables.get_int(SCOPE, 9_000_025), 4);
        // A string destination; slot 2 from `V[1]` reads `SaveData02.sav`,
        // which is missing; with flags bit 0 the variable read is `V[2]`'s
        // value.
        world.variables.set_int(SCOPE, 2_000_001, 2);
        world.variables.set_int(SCOPE, 2_000_002, 1_100_000);
        let commands = [
            command(221, &[3_000_001, 3_000_005, 3_000_000, 0]),
            command(221, &[2_000_030, 2_000_001, 2_000_000, 0]),
            command(221, &[2_000_031, 3_000_005, 2_000_002, 1]),
        ];
        world.variables.set_int(SCOPE, 2_000_030, 99);
        world.variables.set_int(SCOPE, 2_000_031, 99);
        let world = run_to_end(&commands, world);
        assert_eq!(world.variables.string(1), "Slot 4");
        assert_eq!(v(&world, 30), 0);
        assert_eq!(v(&world, 31), 0, "self variables are not read");
        assert_eq!(
            *files.0.borrow(),
            ["Save/System.sav", "Save/System.sav", "Save/SaveData02.sav"]
        );
        assert_eq!(save_path("Save\\\\x.sav".to_owned()), "Save\\x.sav");
    }

    #[test]
    fn sound_files_are_substituted_and_clamped() {
        // A common event playing its string argument (C[5]) as the file, as
        // the Sample Game passes `\cself[9]`.
        let play = EventCommand {
            str_args: vec![WolfString::new("\\cself[5]")],
            ..command(140, &[0x0200_0020, 0, 0, 0, 300, 20, 0, 999])
        };
        let mut caller = command(300, &[0, 0x1010, 0]);
        caller.str_args = vec![WolfString::new("Play"), WolfString::new("SE/Hit.ogg")];
        let events = vec![test_common_event(1, "Play", 0, 1, None, vec![play])];
        let (mut interpreter, mut world) = run(&[caller]);
        world.common_events = crate::common_event::CommonEvents::new(&events);
        interpreter.resume(NONE, &mut world);
        let sounds = interpreter.take_sounds();
        assert_eq!(sounds.len(), 1);
        assert_eq!(sounds[0].file, "SE/Hit.ogg");
        // 300 % volume caps at 2.0 (then the volume curve), 20 % pitch at 0.5,
        // pan 999 at 1.0.
        assert_eq!(
            (sounds[0].volume, sounds[0].pitch, sounds[0].pan),
            (2.0_f32.sqrt(), 0.5, 1.0)
        );
    }

    #[test]
    fn command_175_ends_the_game_and_the_event() {
        let mut world = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(OPCODE_END_GAME, &[]), add(1, 100)]);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::ExitGame)
        );
        assert!(!interpreter.is_running());
        assert_eq!(v(&world, 1), 0, "nothing runs after the end");
    }

    // ---- common events -----------------------------------------------------

    fn world_with(events: Vec<wolf_parsers::CommonEvent>) -> EventWorld {
        EventWorld {
            common_events: crate::common_event::CommonEvents::new(&events),
            ..EventWorld::default()
        }
    }

    #[test]
    fn calls_pass_arguments_and_return_values() {
        // CE 17: C[10] = C[0] * 2, returned. Called like the Sample Game's
        // "Yuichi": 210 [500017, 0x01000001, 17, 1100001].
        let double = command(121, &[1_600_010, 1_600_000, 2, 0x2000]);
        let events = vec![test_common_event(
            17,
            "Double",
            1,
            0,
            Some(10),
            vec![double],
        )];
        let call = command(210, &[500_017, 0x0100_0001, 17, 1_100_001]);
        let world = run_to_end(&[call], world_with(events));
        assert_eq!(world.variables.self_var(SCOPE, 1), 34);
    }

    #[test]
    fn calls_name_the_callee_by_reference_or_relative_offset() {
        // CE n sets V[n] to 1, but CE 2, which calls its next event the way
        // the Sample Game's CE 126 reserves CE 127: relative to itself
        // (600100 is itself).
        let mark = |id: u32| {
            let var = 2_000_000 + i32::try_from(id).unwrap();
            test_common_event(id, "", 0, 0, None, vec![command(121, &[var, 1, 0, 0])])
        };
        let relative = test_common_event(2, "", 0, 0, None, vec![command(210, &[600_101, 0])]);
        let events = vec![mark(0), mark(1), relative, mark(3)];
        // CE 127 "Start Menu" line 136: the ID is in a variable, already
        // offset by 500000 (here V[20]).
        let calls = [
            command(121, &[2_000_020, 500_001, 0, 0]),
            command(210, &[2_000_020, 0]),
            command(210, &[500_000, 0]),
            command(210, &[500_002, 0]),
        ];
        let world = run_to_end(&calls, world_with(events));
        assert_eq!(
            [v(&world, 0), v(&world, 1), v(&world, 2), v(&world, 3)],
            [1, 1, 0, 1]
        );
    }

    #[test]
    fn calls_to_missing_common_events_are_skipped_but_map_events_are_not() {
        let events = vec![test_common_event(3, "", 0, 0, None, Vec::new())];
        let mut world = world_with(events);
        // No CE 99 is an error; a map event the map does not have (here the
        // running one, on a map with no events) is passed over cleanly.
        let calls = [command(210, &[500_099, 0]), command(210, &[-1, 0])];
        assert_eq!(skipped_running(&mut world, &calls), [(210, 0)]);
    }

    #[test]
    fn common_self_variables_outlive_the_call() {
        // CE 5 counts its calls in C[20] and returns the count; C[0] is its
        // argument, refreshed by each call.
        let count = [
            command(121, &[1_600_020, 1, 0, 0x100]),
            command(121, &[1_600_010, 1_600_020, 1_600_000, 0]),
        ];
        let events = vec![test_common_event(
            5,
            "Count",
            1,
            0,
            Some(10),
            count.to_vec(),
        )];
        let calls = [
            command(210, &[500_005, 0x0100_0001, 100, 2_000_001]),
            command(210, &[500_005, 0x0100_0001, 200, 2_000_002]),
        ];
        let world = run_to_end(&calls, world_with(events));
        assert_eq!((v(&world, 1), v(&world, 2)), (101, 202));
        let cself = world.common_selves.get(5).expect("written");
        assert_eq!((cself.int(20), cself.int(0)), (2, 200));
    }

    #[test]
    fn calls_resolve_arguments_in_the_callers_scope() {
        // Outer (CE 1) calls Inner (CE 2) by name with its own C[0] + 1,
        // and returns what Inner returns.
        let inner = test_common_event(
            2,
            "Inner",
            1,
            0,
            Some(10),
            vec![command(121, &[1_600_010, 1_600_000, 100, 0])],
        );
        let mut by_name = command(300, &[0, 0x0100_0001, 1_600_001, 1_600_011]);
        by_name.str_args = vec![WolfString::new("Inner")];
        let outer = test_common_event(
            1,
            "Outer",
            1,
            0,
            Some(11),
            vec![command(121, &[1_600_001, 1_600_000, 1, 0]), by_name],
        );
        let call = command(210, &[500_001, 0x0100_0001, 5, 2_000_000]);
        let world = run_to_end(&[call], world_with(vec![inner, outer]));
        assert_eq!(v(&world, 0), 106);
    }

    #[test]
    fn calls_take_string_arguments_and_defaults() {
        // "Say": message "\cself[5] x\cself[0] (\cself[1])"; C[1] defaults to 1.
        let say = test_common_event(
            3,
            "Say",
            2,
            1,
            None,
            vec![message("\\cself[5] x\\cself[0] (\\cself[1])")],
        );
        // One number (7), one literal string (bit 12) after the name.
        let mut literal = command(300, &[0, 0x1011, 7, 0]);
        literal.str_args = vec![WolfString::new("Say"), WolfString::new("Herb")];
        // One number, one string by reference (S[0]).
        let by_reference = command(210, &[500_003, 0x0011, 2, 3_000_000]);
        let mut world = world_with(vec![say]);
        world.variables.set_string(3_000_000, "Bread");
        assert_eq!(
            messages_with(&[literal, by_reference], world),
            ["Herb x7 (1)", "Bread x2 (1)"]
        );
    }

    #[test]
    fn literal_string_arguments_expand_in_the_callers_scope() {
        // Outer (CE 1, one string) passes "\\cself[5]!" to Say (CE 3);
        // Say's own C[5] is its argument, so only an expansion in Outer's
        // scope gives "Herb!".
        let say = test_common_event(3, "Say", 0, 1, None, vec![message("\\cself[5]")]);
        let mut pass = command(300, &[0, 0x1010]);
        pass.str_args = vec![WolfString::new("Say"), WolfString::new("\\cself[5]!")];
        let outer = test_common_event(1, "Outer", 0, 1, None, vec![pass]);
        let mut call = command(210, &[500_001, 0x1010]);
        call.str_args = vec![WolfString::new("Herb")];
        assert_eq!(
            messages_with(&[call], world_with(vec![outer, say])),
            ["Herb!"]
        );
    }

    #[test]
    fn calls_by_id_skip_the_leading_event_name_slot() {
        // The editor writes 210's `str_args` as ["", text], like 300's
        // [name, text]; literal `j` is `str_args[j + 1]`.
        let say = test_common_event(0, "Say", 0, 1, None, vec![message("\\cself[5]")]);
        let mut call = command(210, &[500_000, 0x1010]);
        call.str_args = vec![WolfString::new(""), WolfString::new("Hello")];
        assert_eq!(messages_with(&[call], world_with(vec![say])), ["Hello"]);
    }

    #[test]
    fn aborts_return_to_the_caller() {
        // Sample Game "Get Item Quantity": an invalid ID shows an error and
        // aborts (172); the caller goes on.
        let checker = test_common_event(
            4,
            "Check",
            1,
            0,
            Some(10),
            vec![
                command(121, &[1_600_010, 9, 0, 0]),
                command(172, &[]),
                command(121, &[1_600_010, 99, 0, 0]),
            ],
        );
        let commands = [
            command(210, &[500_004, 0x0100_0001, 0, 2_000_000]),
            add(1, 1),
        ];
        let world = run_to_end(&commands, world_with(vec![checker]));
        assert_eq!((v(&world, 0), v(&world, 1)), (9, 1), "returned C[10] = 9");
        // At the top level, 172 ends the event.
        let world = run_to_end(&[command(172, &[]), add(1, 1)], EventWorld::default());
        assert_eq!(v(&world, 1), 0);
    }

    #[test]
    fn unknown_calls_are_skipped() {
        let mut by_name = command(300, &[0, 0]);
        by_name.str_args = vec![WolfString::new("Nobody")];
        let commands = [
            command(210, &[500_099, 0]),
            command(210, &[600_100, 3, 1, 2, 3]),
            command(210, &[17, 0]),
            by_name,
            add(0, 1),
        ];
        assert_eq!(v(&run_to_end(&commands, EventWorld::default()), 0), 1);
    }

    #[test]
    fn recursion_stops_at_the_call_depth_limit() {
        // CE 5 adds 1 to V0 and calls itself.
        let recurse = test_common_event(
            5,
            "Recurse",
            0,
            0,
            None,
            vec![add(0, 1), command(210, &[500_005, 0])],
        );
        let (mut interpreter, mut world) = run(&[command(210, &[500_005, 0])]);
        world.common_events = crate::common_event::CommonEvents::new(&[recurse]);
        let mut depth = 0;
        let mut done = None;
        for _ in 0..10 {
            depth = depth.max(interpreter.call_depth());
            done = interpreter.resume(NONE, &mut world);
            if done.is_some() {
                break;
            }
        }
        assert_eq!(done, Some(InterpreterSignal::Completed));
        // The map frame plus 63 common event frames.
        assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
    }

    // ---- databases ---------------------------------------------------------

    fn db_world() -> EventWorld {
        EventWorld {
            databases: crate::database::Databases::new(
                Some(test_database()),
                Some(test_database()),
                None,
            ),
            ..EventWorld::default()
        }
    }

    /// Command 250 on "Owned Items" (type and field by name) row `data`.
    fn owned(data: i32, flags: i32, value: i32) -> EventCommand {
        EventCommand {
            str_args: ["", "Owned Items", "", "Owned Quantity"]
                .map(WolfString::new)
                .to_vec(),
            ..command(250, &[4, data, 0, 0x50000 | flags, value])
        }
    }

    fn quantity(world: &EventWorld, data: i32) -> Option<crate::database::DbCell> {
        let address = crate::database::DbAddress {
            type_name: Some("Owned Items"),
            type_index: 0,
            data_name: None,
            data_index: data,
            field_name: None,
            field_index: 0,
        };
        world
            .databases
            .get(crate::database::DbKind::Variable, &address)
    }

    /// A string-valued 122 with source `source`: `S[0]` from `int_arg`.
    fn assign_string(dest: i32, text: &str) -> EventCommand {
        EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[dest, 0, 0])
        }
    }

    #[test]
    fn command_250_reads_a_field_name_with_data_minus_3() {
        // A common event reading field names: `[type, -3, field, 0x1000, dest]`.
        let name = db_world()
            .databases
            .field_name(crate::database::DbKind::Variable, 0, 0)
            .expect("field 0 of type 0");
        let into_string = command(250, &[0, -3, 0, 0x1000, 3_000_000]);
        let world = run_to_end(&[into_string], db_world());
        assert_eq!(world.variables.string(0), name);
        // A number takes the field's index instead.
        let into_number = command(250, &[0, -3, 0, 0x1000, 2_000_000]);
        let mut start = db_world();
        start.variables.set_int(SCOPE, 2_000_000, 77);
        let world = run_to_end(&[into_number], start);
        assert_eq!(v(&world, 0), 0);
        let into_number = command(250, &[1, -3, 1, 0x1000, 2_000_000]);
        let world = run_to_end(&[into_number], db_world());
        assert_eq!(v(&world, 0), 1);
    }

    #[test]
    fn database_references_read_as_operands() {
        // CDB "Owned Items" row 1 quantity 3; UDB "Items" row 1 price 8.
        let mut world = db_world();
        for n in 0..5 {
            world.variables.set_int(SCOPE, 2_000_000 + n, 5);
        }
        let commands = [
            command(121, &[2_000_000, 1_100_000_100, 0, 0]),
            command(121, &[2_000_001, 1_001_000_101, 0, 0]),
            // No type 7, no system database, a string field read as a number.
            command(121, &[2_000_002, 1_107_000_000, 0, 0]),
            command(121, &[2_000_003, 1_300_000_000, 0, 0]),
            command(121, &[2_000_004, 1_001_000_100, 0, 0]),
        ];
        let world = run_to_end(&commands, world);
        let read: Vec<i32> = (0..5).map(|n| v(&world, n)).collect();
        assert_eq!(read, [3, 8, 0, 0, 0]);
    }

    #[test]
    fn database_references_are_destinations() {
        use crate::database::DbCell::Int;
        let before = db_world();
        let commands = [
            command(121, &[1_100_000_100, 9, 0, 0]),
            command(121, &[1_001_000_101, 20, 0, 0]),
            // Out of range, and a number into a string field: ignored.
            command(121, &[1_107_000_000, 9, 0, 0]),
            command(121, &[1_300_000_000, 9, 0, 0]),
            command(121, &[1_001_000_100, 9, 0, 0]),
        ];
        let world = run_to_end(&commands, before.clone());
        assert_eq!(quantity(&world, 1), Some(Int(9)));
        let price =
            |world: &EventWorld| world.databases.user.as_ref().unwrap().types[1].get_int(1, 1);
        assert_eq!(price(&world), Some(20));
        let mut expected = before;
        expected.databases.variable.as_mut().unwrap().types[0].data[1].int_values[0] = 9;
        expected.databases.user.as_mut().unwrap().types[1].data[1].int_values[0] = 20;
        assert_eq!(world.databases, expected.databases, "nothing else changed");
    }

    #[test]
    fn the_first_variable_database_cell_is_a_destination() {
        use crate::database::DbCell::Int;
        let world = run_to_end(&[command(121, &[1_100_000_000, 100, 0, 0])], db_world());
        let cell = crate::database::DbAddress {
            type_name: None,
            type_index: 0,
            data_name: None,
            data_index: 0,
            field_name: None,
            field_index: 0,
        };
        assert_eq!(
            world
                .databases
                .get(crate::database::DbKind::Variable, &cell),
            Some(Int(100))
        );
    }

    #[test]
    fn database_references_compare_in_conditions() {
        let commands = [
            command(111, &[1, 1_100_000_100, 3, 2]),
            command(401, &[1]),
            at(1, message("three")),
            command(499, &[]),
        ];
        assert_eq!(messages_with(&commands, db_world()), ["three"]);
        let commands = [
            command(111, &[0x11, 1_107_000_000, 0, 2]),
            command(401, &[1]),
            at(1, message("out of range reads 0")),
            command(420, &[0]),
            at(1, message("else")),
            command(499, &[]),
        ];
        assert_eq!(
            messages_with(&commands, db_world()),
            ["out of range reads 0"]
        );
    }

    #[test]
    fn database_references_read_and_write_strings() {
        use crate::database::DbCell::Str;
        // S[0] = UDB "Items" row 1 name (source 2, a variable reference);
        // a CDB string reference as destination takes a literal.
        let copy = command(122, &[3_000_000, 2, 1_001_000_100]);
        let world = run_to_end(&[copy], db_world());
        assert_eq!(world.variables.string(0), "Herb");
        // An out-of-range reference reads as the empty string.
        let mut world = db_world();
        world.variables.strings.insert(0, "kept?".into());
        let copy = command(122, &[3_000_000, 2, 1_107_000_000]);
        let world = run_to_end(&[copy], world);
        assert_eq!(world.variables.string(0), "");
        let write = assign_string(1_101_000_100, "Moss");
        let world = run_to_end(&[write], db_world());
        let address = crate::database::DbAddress {
            type_name: None,
            type_index: 1,
            data_name: None,
            data_index: 1,
            field_name: None,
            field_index: 0,
        };
        assert_eq!(
            world
                .databases
                .get(crate::database::DbKind::Variable, &address),
            Some(Str("Moss".into()))
        );
    }

    #[test]
    fn database_operations_write_and_read_cells() {
        use crate::database::DbCell::Int;
        // Sample Game "Change Items": += amount, at least 0, at most max;
        // then read back (bit 12) into V0.
        let commands = [
            owned(17, 0x10, 5),
            owned(17, 0x60, 0),
            owned(17, 0x70, 3),
            owned(17, 0x1000, 2_000_000),
            owned(1, 0x1010, 2_000_000),
        ];
        let world = run_to_end(&commands, db_world());
        assert_eq!(quantity(&world, 17), Some(Int(3)));
        assert_eq!(v(&world, 0), 6, "3 read, then += row 1's 3");
        // A read does not need the low nibble to be 0 (a game's
        // `250 [.., 4609, ..]` reads with 0x1201).
        let world = run_to_end(&[owned(1, 0x1001, 2_000_000)], db_world());
        assert_eq!(v(&world, 0), 3, "row 1's quantity, read with nibble 1");
        // Data indices resolve as references.
        let mut world = db_world();
        world.variables.set_int(SCOPE, 2_000_009, 1);
        let world = run_to_end(&[owned(2_000_009, 0x20, 1)], world);
        assert_eq!(quantity(&world, 1), Some(Int(2)));
    }

    #[test]
    fn database_writes_to_minus_two_reset_to_defaults() {
        use crate::database::DbCell::Int;
        let price = |world: &EventWorld, row| {
            world.databases.variable.as_ref().unwrap().types[1].get_int(row, 1)
        };
        // CE 144 line 11 `[10, C0, -2, 0x10000, ..]`: the field is -2, so
        // the row goes back to its defaults (Price 5); the value is unused.
        let row = command(250, &[1, 1, -2, 0, 999]);
        let world = run_to_end(&[row], db_world());
        assert_eq!((price(&world, 0), price(&world, 1)), (Some(1), Some(5)));
        // CE 82 line 4 `[16, -2, 47, 0x10000, C20]`: data -2 resets the
        // whole type, dropping rows written past the loaded ones, whatever
        // the field and operator (here `+=`).
        let commands = [
            owned(5, 0, 7),
            command(250, &[1, -2, 1, 0x10, 999]),
            EventCommand {
                str_args: ["", "Owned Items"].map(WolfString::new).to_vec(),
                ..command(250, &[4, -2, 0, 0x10000, 0])
            },
        ];
        let world = run_to_end(&commands, db_world());
        assert_eq!((price(&world, 0), price(&world, 1)), (Some(5), Some(5)));
        assert_eq!(quantity(&world, 1), Some(Int(0)));
        let variable = world.databases.variable.as_ref().unwrap();
        assert_eq!(variable.types[0].data.len(), 2);
        // A read of -2 is no reset: it reads nothing.
        let mut world = db_world();
        let read = command(250, &[1, 1, -2, 0x1000, 2_000_000]);
        assert_eq!(skipped_running(&mut world, &[read]), []);
        assert_eq!(price(&world, 1), Some(8));
    }

    #[test]
    fn database_operations_handle_strings_and_names() {
        // Sample Game "Change Items" reads the user database's item name
        // into C[8]; here into S[0], with the data row given by name too.
        let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
        name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
        let mut world = run_to_end(&[name.clone()], db_world());
        assert_eq!(world.variables.string(0), "Herb");
        // Literal string writes to the user database (low nibble 2): = then
        // += append.
        let mut write = command(250, &[1, 0, 0, 0x50202]);
        write.str_args = ["Bread", "Items", "", "Item Name"]
            .map(WolfString::new)
            .to_vec();
        let mut append = write.clone();
        append.int_args[3] = 0x50212;
        append.str_args[0] = WolfString::new(" Roll");
        let read_row_0 = EventCommand {
            int_args: vec![2, 0, 0, 0x51200, 3_000_001],
            ..name
        };
        world = run_to_end(&[write, append, read_row_0], world);
        assert_eq!(world.variables.string(1), "Bread Roll");
        // Reading with op 1 appends the cell to the variable (Sample Game CE 185
        // appends an ally's title to its name).
        let mut append_read = command(250, &[2, 1, 0, 0x51210, 3_000_001]);
        append_read.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
        let world = run_to_end(&[append_read], world);
        assert_eq!(world.variables.string(1), "Bread RollHerb");
        // Not loaded (system database) or undecoded flags: nothing happens.
        let mut system = owned(17, 0, 5);
        system.int_args[3] = 0x51100;
        let mut odd = owned(17, 0, 5);
        odd.int_args[3] = 0x90000;
        let world = run_to_end(&[system, odd], db_world());
        assert_eq!(quantity(&world, 17), Some(crate::database::DbCell::Int(0)));
    }

    #[test]
    fn database_string_writes_expand_value_codes_in_the_callers_scope() {
        // Sample Game CE 86 line 39 writes " \cself[7]" into a shop item's
        // string cell: the code is the caller's C[7] ("Gold") at write time,
        // not the common event that later reads the cell.
        let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
        name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
        let mut literal = command(250, &[1, 1, 0, 0x50202]);
        literal.str_args = [" \\cself[7]", "Items", "", "Item Name"]
            .map(WolfString::new)
            .to_vec();
        let mut copy = command(250, &[1, 0, 0, 0x50200, 3_000_001]);
        copy.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
        let set_string = |index: i32, text: &str| EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(122, &[index, 0])
        };
        let mut read_copy = name.clone();
        read_copy.int_args[1] = 0;
        read_copy.int_args[4] = 3_000_003;
        let body = vec![
            set_string(1_600_007, "Gold"),
            set_string(3_000_001, "<\\cself[7]>"),
            literal,
            copy,
            name,
            read_copy,
        ];
        let events = vec![test_common_event(86, "shop", 0, 0, None, body)];
        let mut world = world_with(events);
        world.databases = db_world().databases;
        let world = run_to_end(&[command(210, &[500_086, 0])], world);
        assert_eq!(
            world.variables.string(0),
            " Gold",
            "literal write expands \\cself in the caller"
        );
        assert_eq!(
            world.variables.string(3),
            "<Gold>",
            "string variable write expands too"
        );
    }

    fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
        let mut keys = InputSnapshot::NONE;
        f(&mut keys);
        keys
    }

    fn held(keys: InputSnapshot) -> ControlInput {
        ControlInput::between(&keys, &keys)
    }

    #[test]
    fn key_polls_read_held_keys() {
        // Town Exit: 123 [1100001, 48], "key input is 0" when neither
        // confirm nor cancel is held.
        let poll = [command(123, &[1_100_001, 48])];
        let mut world = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        for (input, expected) in [
            (NONE, 0),
            (held(keys(|k| k.action = true)), 10),
            (held(keys(|k| k.cancel = true)), 11),
            (held(keys(|k| k.up = true)), 0),
        ] {
            interpreter.start(SCOPE, &poll);
            assert_eq!(
                interpreter.resume(input, &mut world),
                Some(InterpreterSignal::Completed),
                "a poll never waits"
            );
            assert_eq!(world.variables.get_int(SCOPE, 1_100_001), expected);
        }
    }

    #[test]
    fn key_waits_block_until_a_masked_key_is_pressed() {
        // "Pausing Message": 123 [C10, 176] waits for confirm or cancel.
        let pause = test_common_event(
            30,
            "pause",
            0,
            0,
            Some(10),
            vec![command(123, &[1_600_010, 176])],
        );
        let mut world = world_with(vec![pause]);
        let mut interpreter = EventInterpreter::new();
        let call = command(210, &[500_030, 0x0100_0000, 2_000_000]);
        interpreter.start(SCOPE, &[call, message("after")]);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert!(interpreter.is_waiting_for_key());
        // Held from before, other keys, and keys outside the mask: no.
        let still = [
            held(keys(|k| k.action = true)),
            ControlInput::press(keys(|k| k.up = true)),
            ControlInput::press(keys(|k| k.sub = true)),
        ];
        for input in still {
            assert_eq!(interpreter.resume(input, &mut world), None, "{input:?}");
        }
        // The press answers it and the turn ends there; the
        // event goes on next frame.
        let cancel = ControlInput::press(keys(|k| k.cancel = true));
        assert_eq!(interpreter.resume(cancel, &mut world), None);
        assert!(!interpreter.is_waiting_for_key());
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
        assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 11);
        // Pressed on the command's own frame, the key answers at once, and
        // the turn ends all the same.
        let (mut interpreter, mut world) =
            run(&[command(123, &[2_000_001, 176]), message("after")]);
        assert_eq!(interpreter.resume(cancel, &mut world), None);
        assert!(!interpreter.is_waiting_for_key());
        assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 11);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    }

    #[test]
    fn a_press_is_spent_once() {
        // The confirm that closes a message does not also answer the key
        // wait right after it.
        let commands = [
            message("Pausing"),
            command(123, &[2_000_001, 176]),
            message("after"),
        ];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("Pausing"));
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert!(interpreter.is_waiting_for_key());
        let held_confirm = held(keys(|k| k.action = true));
        assert_eq!(interpreter.resume(held_confirm, &mut world), None);
        assert!(interpreter.is_waiting_for_key());
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    }

    /// Confirm held on a tick where system variable 59 makes it repeat.
    fn repeating_confirm() -> ControlInput {
        let mut input = held(keys(|k| k.action = true));
        input.wait.confirm = true;
        input
    }

    #[test]
    fn key_wait_held_key_does_not_skip_subsequent_wait() {
        // Two back-to-back waits for confirm or cancel (a page-by-page text
        // engine): the press that answers the first one, still held and
        // repeating when the second starts, does not answer it too.
        let commands = [
            command(123, &[2_000_001, 176]),
            command(123, &[2_000_002, 176]),
            message("after"),
        ];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
        for _ in 0..4 {
            assert_eq!(interpreter.resume(repeating_confirm(), &mut world), None);
            assert!(interpreter.is_waiting_for_key());
            assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
        }
        // Let go, and the next press answers the second wait.
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert!(interpreter.is_waiting_for_key());
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert!(!interpreter.is_waiting_for_key());
        assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 10);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    }

    #[test]
    fn key_wait_held_key_does_not_answer_a_wait_that_starts_later() {
        // The consumed key is also refused by a wait that starts while it
        // is still repeating, but another key answers it at once.
        let commands = [
            command(123, &[2_000_001, 176]),
            command(121, &[2_000_003, 1, 0, 0]),
            command(123, &[2_000_002, 176]),
        ];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert_eq!(interpreter.resume(repeating_confirm(), &mut world), None);
        assert_eq!(world.variables.get_int(SCOPE, 2_000_003), 1);
        assert!(interpreter.is_waiting_for_key());
        let mut both = held(keys(|k| {
            k.action = true;
            k.cancel = true;
        }));
        both.wait.confirm = true;
        both.pressed.cancel = true;
        assert_eq!(interpreter.resume(both, &mut world), None);
        assert!(!interpreter.is_waiting_for_key());
        assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 11);
    }

    #[test]
    fn key_wait_consumes_press_edge() {
        // The press that answers a wait ends the turn: a command after it
        // (a "pressed" poll) runs on the next tick and sees none of it.
        let poll_pressed = command(123, &[2_000_002, 0x2_0010]);
        let commands = [command(123, &[2_000_001, 176]), poll_pressed];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
        assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
        assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
        assert_eq!(
            interpreter.resume(held(keys(|k| k.action = true)), &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
    }

    #[test]
    fn held_directions_are_not_consumed_so_they_keep_repeating() {
        assert!(!key_input::consumable(2));
        assert!(!key_input::consumable(9));
        assert!(key_input::consumable(crate::key_input::KEY_CONFIRM));
        assert!(key_input::consumable(100 + 0x2C));
    }

    #[test]
    fn pro_thumbnail_and_skip_marker_opcodes_are_silent_no_ops() {
        for opcode in [OPCODE_PRO_SAVE_THUMBNAIL, OPCODE_PRO_SKIP_MARKER] {
            let commands = [command(opcode, &[]), command(121, &[2_000_001, 7, 0, 0])];
            let (mut interpreter, mut world) = run(&commands);
            assert_eq!(
                interpreter.resume(NONE, &mut world),
                Some(InterpreterSignal::Completed),
                "opcode {opcode}"
            );
            assert_eq!(v(&world, 1), 7, "opcode {opcode}");
            assert!(interpreter.take_unsupported().is_empty(), "opcode {opcode}");
        }
        assert_eq!(
            (OPCODE_PRO_SAVE_THUMBNAIL, OPCODE_PRO_SKIP_MARKER),
            (1000, 1002)
        );
    }

    #[test]
    fn a_loaded_save_purges_the_call_stack_and_the_reservations() {
        // Command 220 inside a called common event: the load drops the
        // whole stack, and the common event and map events reserved before
        // it are forgotten.
        let memory = crate::save::MemorySaves::new();
        let saved = crate::save::SaveData {
            map_id: 2,
            position: (3, 4),
            ..crate::save::SaveData::default()
        };
        crate::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
        let mut world = world_with(vec![crate::test_support::test_common_event(
            1,
            "Loader",
            0,
            0,
            None,
            vec![command(220, &[1, 1]), add(1, 1)],
        )]);
        world.saves = crate::save::Saves::new(std::rc::Rc::new(memory));
        world.reserved_common_event = Some(9);
        world.start_requests.push(3);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(210, &[500_001, 0]), add(2, 1)]);
        assert!(matches!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::GameLoaded { .. })
        ));
        assert!(!interpreter.is_running(), "no frame is left to resume");
        assert_eq!(world.reserved_common_event, None);
        assert_eq!(world.start_requests, Vec::<u32>::new());
        assert_eq!((v(&world, 1), v(&world, 2)), (0, 0));
    }

    #[test]
    fn events_and_random_references_draw_from_one_generator() {
        // Command 121 `V[0] = rand(0..=999_999)` and a read of
        // `8_000_000 + 999_999` step the one generator: the same seed
        // written to system variable 110 replays both.
        const SEED: i32 = 9_000_110;
        let run = |seed: i32| {
            let mut world = EventWorld::default();
            world.variables.set_int(SCOPE, SEED, seed);
            let mut interpreter = EventInterpreter::new();
            interpreter.start(
                SCOPE,
                &[
                    command(121, &[2_000_000, 0, 999_999, 0x6000]),
                    command(121, &[2_000_001, 8_999_999, 0, 0]),
                    command(121, &[2_000_002, 0, 999_999, 0x6000]),
                ],
            );
            interpreter.resume(NONE, &mut world);
            let at = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
            (at(0), at(1), at(2), world.variables.get_int(SCOPE, SEED))
        };
        assert_eq!(run(1234), run(1234), "one seed, one sequence");
        assert_ne!(run(1234), run(4321));
        let (a, b, c, _) = run(1234);
        assert!(
            a != 0 && b != 0 && c != 0,
            "the rolls are not all zero: {a} {b} {c}"
        );
        // The event rolls and the reference read are three steps of one
        // sequence.
        let mut walk = SeededRandom::new(0);
        walk.set_seed(1234);
        assert_eq!(a, walk.range_inclusive(0, 999_999));
        assert_eq!(b, walk.range_inclusive(0, 999_999));
        assert_eq!(c, walk.range_inclusive(0, 999_999));
        // The event roll moved the generator the variable reads.
        let (_, _, _, state) = run(1234);
        assert_ne!(state, 1234);
        // Writing 110 from an event re-seeds what the next event roll uses.
        let mut world = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[
                command(121, &[SEED, 77, 0, 0]),
                command(121, &[2_000_000, 0, 999_999, 0x6000]),
            ],
        );
        interpreter.resume(NONE, &mut world);
        let mut expected = SeededRandom::new(0);
        expected.set_seed(77);
        assert_eq!(
            world.variables.get_int(SCOPE, 2_000_000),
            expected.range_inclusive(0, 999_999)
        );
        assert!(world.random().is_shared_with(world.variables.random()));
    }

    #[test]
    fn random_operations_roll_inside_the_range() {
        // "Select an enemy group at random": 121 [C11, 1, 3, 0x6000];
        // "±20,000 range"; percentage checks with -=.
        let roll = |a: i32, b: i32, flags: i32, seed: u64| {
            let mut world = EventWorld::default();
            world.set_random(SeededRandom::new(seed));
            world.variables.set_int(SCOPE, 2_000_000, 1_000);
            let mut interpreter = EventInterpreter::new();
            interpreter.start(SCOPE, &[command(121, &[2_000_000, a, b, flags])]);
            interpreter.resume(NONE, &mut world);
            world.variables.get_int(SCOPE, 2_000_000)
        };
        let groups: Vec<i32> = (0..300).map(|seed| roll(1, 3, 0x6000, seed)).collect();
        assert!(groups.iter().all(|g| (1..=3).contains(g)));
        for group in 1..=3 {
            assert!(groups.contains(&group), "group {group} is picked");
        }
        let spread: Vec<i32> = (0..300)
            .map(|seed| roll(-20_000, 20_000, 0x6000, seed))
            .collect();
        assert!(spread.iter().all(|v| (-20_000..=20_000).contains(v)));
        let checks: Vec<i32> = (0..300).map(|seed| roll(0, 99, 0x6200, seed)).collect();
        assert!(
            checks.iter().all(|v| (901..=1_000).contains(v)),
            "1000 -= 0..=99"
        );
        assert_eq!(roll(0, 99, 0x6000, 7), roll(0, 99, 0x6000, 7), "same seed");
        assert_eq!(roll(4, 4, 0x6000, 1), 4);
    }

    /// Runs `commands` to the end and returns the world.
    fn world_after(commands: &[EventCommand]) -> EventWorld {
        run_to_end(commands, EventWorld::default())
    }

    fn picture(int_args: &[i32], text: &str) -> EventCommand {
        EventCommand {
            str_args: vec![WolfString::new(text)],
            ..command(150, int_args)
        }
    }

    #[test]
    fn a_window_from_a_string_variable_expands_the_stored_template() {
        use crate::picture::PictureSource;
        use crate::test_support::{db_type, field, row};
        use wolf_parsers::{DbValueIndex, WolfDatabase};
        // The UTF-8 3.x game CE 429, the name tag: `122 [C9 <- UDB type 16 data 0
        // field 0]` stores the text `\udb[41:\v[70]:0]`, and the type-4 show
        // `150 [4160, 12050, ...]` takes the window image from C9; the
        // nested codes expand to the menu type's window file (type 41 data
        // `V[70]`).
        let string_type = |text: &str| {
            db_type(
                "Strings",
                vec![field("File", 0, DbValueIndex::String(0))],
                vec![row(vec![], &[text])],
            )
        };
        let mut types: Vec<_> = (0..42).map(|_| string_type("")).collect();
        types[16] = string_type("\\udb[41:\\v[70]:0]");
        types[41] = db_type(
            "Menu types",
            vec![field("Window", 0, DbValueIndex::String(0))],
            vec![
                row(vec![], &["SystemFile/Window_blue.png"]),
                row(vec![], &["SystemFile/Window_tropical.png"]),
            ],
        );
        let body = vec![
            command(122, &[1_600_009, 1, 1_016_000_000]),
            picture(
                &[4160, 12050, 0, 120, 20, 1, 255, 70, 153, 100, 0, 1_600_009],
                "",
            ),
        ];
        let events = vec![test_common_event(429, "name tag", 0, 0, None, body)];
        let mut world = world_with(events);
        world.databases = crate::database::Databases::new(
            Some(WolfDatabase {
                is_utf8: true,
                types,
            }),
            None,
            None,
        );
        let call = [command(210, &[500_429, 0])];
        let window = |world: &EventWorld| {
            world
                .pictures
                .get(12050)
                .expect("picture 12050")
                .source
                .clone()
        };
        let file = |name: &str| PictureSource::Window {
            file: name.to_owned(),
            width: 120,
            height: 20,
        };
        let mut world = run_to_end(&call, world);
        assert_eq!(window(&world), file("SystemFile/Window_blue.png"));
        // The menu type index is read when the picture is shown.
        world.variables.set_int(SCOPE, 2_000_070, 1);
        let world = run_to_end(&call, world);
        assert_eq!(window(&world), file("SystemFile/Window_tropical.png"));
    }

    #[test]
    fn a_file_picture_from_a_string_variable_expands_its_codes_too() {
        use crate::picture::PictureSource;
        let mut world = EventWorld::default();
        world
            .variables
            .set_string(3_000_000, "Picture/Face_\\v[3].png");
        world.variables.set_int(SCOPE, 2_000_003, 4);
        let show = picture(&[4112, 7, 0, 1, 1, 1, 255, 0, 0, 100, 0, 3_000_000], "");
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[show]);
        while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
        assert_eq!(
            world.pictures.get(7).expect("picture").source,
            PictureSource::File("Picture/Face_4.png".to_owned())
        );
    }

    #[test]
    fn a_picture_file_loses_the_line_end_a_windows_editor_left_on_it() {
        use crate::picture::PictureSource;
        // A name typed on Windows can end in CR LF.
        let mut world = EventWorld::default();
        world.variables.set_string(3_000_000, "Picture/B.png\r\n ");
        let literal = picture(&[0, 3, 0, 1, 1, 1, 255, 0, 0, 100, 0], "Picture/A.png\r\n");
        let from_variable = picture(&[16, 4, 0, 1, 1, 1, 255, 0, 0, 100, 0, 3_000_000], "");
        let world = run_to_end(&[literal, from_variable], world);
        let file = |id| world.pictures.get(id).expect("picture").source.clone();
        assert_eq!(file(3), PictureSource::File("Picture/A.png".to_owned()));
        assert_eq!(file(4), PictureSource::File("Picture/B.png".to_owned()));
    }

    #[test]
    fn pictures_show_move_and_erase() {
        use crate::picture::{Anchor, PictureSource};
        // CE 63 "Message Window": a window from string variable C9 at
        // (C32, C33), centered, sized C38 x C39, over 5 ticks.
        let window = picture(
            &[
                4160, 1_600_020, 5, 1_600_038, 1_600_039, 1, 255, 1_600_032, 1_600_033, 100, 0,
                1_600_009,
            ],
            "",
        );
        let set = |n: i32, v: i32| command(121, &[1_600_000 + n, v, 0, 0]);
        let file = EventCommand {
            str_args: vec![WolfString::new("SystemFile/WindowBase.png")],
            ..command(122, &[1_600_009, 0])
        };
        let body = vec![
            set(20, 7),
            set(38, 200),
            set(39, 60),
            set(32, 160),
            set(33, 120),
            file,
            window,
        ];
        let events = vec![test_common_event(63, "window", 0, 0, None, body)];
        let world = run_to_end(&[command(210, &[500_063, 0])], world_with(events));
        let shown = world.pictures.get(7).expect("picture 7");
        assert_eq!(
            shown.source,
            PictureSource::Window {
                file: "SystemFile/WindowBase.png".to_owned(),
                width: 200,
                height: 60
            }
        );
        assert_eq!(
            (shown.anchor, shown.target().x, shown.target().y),
            (Anchor::Center, 160, 120)
        );
        assert_eq!(shown.look.opacity, 0, "fades in over 5 ticks");

        // Move: "same" for everything but the position, over 5 ticks, then
        // erase pictures 7..=8 at once.
        let mut world = world;
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (8, 8),
            delay: 0,
            action: crate::picture::PictureAction::Erase { duration: 0 },
        });
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[picture(
                &[
                    4_198_145, 7, 5, 0, 0, SAME, SAME, 10, 20, SAME, SAME, 0, 16_777_216, 0,
                ],
                "",
            )],
        );
        interpreter.resume(NONE, &mut world);
        let moved = world.pictures.get(7).unwrap();
        assert_eq!((moved.target().x, moved.target().y), (10, 20));
        assert_eq!(moved.anchor, Anchor::Center, "moves keep the anchor");
        assert!(moved.is_moving());
        for _ in 0..5 {
            world.pictures.tick();
        }
        assert_eq!(world.pictures.get(7).unwrap().look.x, 10);
        let world = run_to_end(&[command(150, &[16_777_218, 7, 0, 0, 0, 8])], world);
        assert!(world.pictures.is_empty());
    }

    #[test]
    fn editor_debug_commands_are_silent_no_ops() {
        // CE 112 "Create Equipment List" runs 107 at line 11:
        // Game.exe's two handlers only set a flag and report success.
        let mut world = EventWorld::default();
        let commands = [command(106, &[]), command(107, &[])];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
        assert!(interpreter.take_unsupported().is_empty());
        assert_eq!((OPCODE_DEBUG_TEXT, OPCODE_CLEAR_DEBUG_TEXT), (106, 107));
    }

    #[test]
    fn a_shown_picture_is_white_unless_the_color_is_given_or_kept() {
        // CE 93: an empty slot shows 12040 + slot in [60, 60, 100]; the
        // equipped item shows the same picture with 11 arguments and is
        // white again.
        let blue = [
            32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 33_554_432, 0, 0, 60, 60, 100,
        ];
        let white = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0];
        let same = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 16_777_216, 0];
        let color = |world: &EventWorld| {
            let shown = world.pictures.get(12_040).unwrap();
            (shown.look.color, shown.target().color)
        };
        let world = world_after(&[picture(&blue, "Hi")]);
        assert_eq!(color(&world), ([60, 60, 100], [60, 60, 100]));
        // Omitted, or a color flag of 0: reset to white.
        let world = run_to_end(&[picture(&white, "Hi")], world);
        assert_eq!(color(&world), ([100; 3], [100; 3]));
        let world = world_after(&[picture(&blue, "Hi"), picture(&white, "Hi")]);
        assert_eq!(color(&world).1, [100; 3]);
        let zero_flag = [
            32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 0, 0, 0, 60, 60, 100,
        ];
        let world = world_after(&[picture(&blue, "Hi"), picture(&zero_flag, "Hi")]);
        assert_eq!(color(&world).1, [100; 3]);
        // COLOR_SAME keeps what the picture had.
        let world = world_after(&[picture(&blue, "Hi"), picture(&same, "Hi")]);
        assert_eq!(color(&world).1, [60, 60, 100]);
    }

    #[test]
    fn text_pictures_expand_their_codes() {
        use crate::picture::PictureSource;
        // CE 39 "Switch Pixel Movement" debug text, C11 = 3, C12 = -4
        // (passed as call arguments 0 and 1 here).
        let debug = picture(
            &[32, 999_888, 0, 1, 1, 1, 255, 0, 0, 100, 0],
            "\\E\\f[12]Speed X \\cself[0] Y \\cself[1]",
        );
        let events = vec![test_common_event(39, "debug", 2, 0, None, vec![debug])];
        let world = run_to_end(&[command(210, &[500_039, 2, 3, -4])], world_with(events));
        let Some(PictureSource::Text(text)) = world.pictures.get(999_888).map(|p| &p.source) else {
            panic!("text picture 999888");
        };
        assert_eq!(text.plain(), "Speed X 3 Y -4");
        // Erase, reset delay and a delayed move.
        let world = world_after(&[
            picture(&[32, 1, 0, 1, 1, 1, 255, 0, 0, 100, 0], "<C>Hi"),
            command(150, &[67, 1]),
            command(150, &[2, 1, 0, 3]),
        ]);
        assert!(world.pictures.get(1).is_some(), "erase waits its delay");
        let mut world = world;
        for _ in 0..3 {
            world.pictures.tick();
        }
        assert!(world.pictures.get(1).is_none());
    }

    #[test]
    fn pictures_take_files_and_variable_arguments() {
        use crate::picture::PictureSource;
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_005, 42);
        world
            .variables
            .set_string(3_000_001, "Picture/FaceGraphic_Edy.png");
        let world = run_to_end(
            &[
                // File by string variable S1, at (V5, 8), anchor bottom-right.
                command(
                    150,
                    &[0x4010, 3, 0, 1, 1, 1, 128, 2_000_005, 8, 50, 0, 3_000_001],
                ),
                picture(&[0, 4, 0, 2, 3, 2, 255, 0, 0, 100, 0], "Picture/Test.png"),
            ],
            world,
        );
        let face = world.pictures.get(3).unwrap();
        assert_eq!(
            face.source,
            PictureSource::File("Picture/FaceGraphic_Edy.png".to_owned())
        );
        assert_eq!((face.look.x, face.look.y, face.look.opacity), (42, 8, 128));
        assert_eq!((face.look.zoom_width, face.look.zoom_height), (50, 50));
        assert_eq!(face.anchor, crate::picture::Anchor::BottomRight);
        let sheet = world.pictures.get(4).unwrap();
        assert_eq!((sheet.divisions, sheet.pattern), ((2, 3), 2));
    }

    /// Map 3, 20 x 15 tiles: the hero on (7, 11) facing up; event 7 (the
    /// running event, [`SCOPE`]) half a tile left of (5, 3) on page 1
    /// (trigger 1, range 2 x 0); event 12 on (2, 2) with no page.
    fn info_map() -> MapInfo {
        use crate::contact::HalfPoint;
        use crate::map_info::{CharacterInfo, EventInfo};
        let event = |id, x, y, page| CharacterInfo {
            position: HalfPoint { x, y },
            direction: 4,
            event: Some(EventInfo {
                id,
                page,
                trigger: 1,
                range: (2, 0),
                erased: false,
            }),
            ..CharacterInfo::default()
        };
        MapInfo {
            map_id: 3,
            size: (20, 15),
            hero: CharacterInfo {
                position: HalfPoint::of_tile(7, 11),
                direction: 8,
                event: None,
                ..CharacterInfo::default()
            },
            events: vec![event(7, 9, 6, Some(0)), event(12, 4, 4, None)],
            ..MapInfo::default()
        }
    }

    /// Runs `commands` as event 7 on [`info_map`]; returns `V[0..n]` and the
    /// indices of the commands skipped.
    fn read_info(commands: &[EventCommand], n: i32) -> (Vec<i32>, Vec<usize>) {
        read_info_on(info_map(), commands, n)
    }

    /// Like [`read_info`], on `map`.
    fn read_info_on(map: MapInfo, commands: &[EventCommand], n: i32) -> (Vec<i32>, Vec<usize>) {
        let mut world = EventWorld {
            map_info: map,
            ..EventWorld::default()
        };
        world.variables.set_int(SCOPE, 2_000_090, 12);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        interpreter.resume(NONE, &mut world);
        let values = (0..n)
            .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
            .collect();
        let skipped = interpreter.take_unsupported();
        (values, skipped.iter().map(|s| s.index).collect())
    }

    #[test]
    fn info_reads_characters() {
        let read =
            |i: i32, character, field| command(124, &[2_000_000 + i, 0x1000, character, field]);
        let (values, skipped) = read_info(
            &[
                // The hero: tile, precise position, direction (Sample Game
                // "Random Encounter" reads fields 0 and 1).
                read(0, -2, 0),
                read(1, -2, 1),
                read(2, -2, 2),
                read(3, -2, 3),
                read(4, -2, 5),
                // This event (-1): its half-tile position truncates.
                read(5, -1, 0),
                read(6, -1, 1),
                read(7, -1, 2),
                read(8, -1, 10),
                read(9, -1, 12),
                read(10, -1, 13),
                read(11, -1, 14),
                read(12, -1, 15),
                // Event 12 by reference (`V[90]`): no page.
                read(13, 2_000_090, 12),
                read(14, 2_000_090, 13),
                // No event 99: -1; past the field switch: 0.
                read(15, 99, 0),
                read(16, -2, 31),
                // A follower is not kept on the map: -1; the hero's height
                // off the ground is 0.
                read(17, -3, 0),
                read(18, -2, 4),
            ],
            19,
        );
        assert_eq!(
            values,
            [
                7, 11, 14, 22, 8, // hero
                4, 3, 9, 7, 1, 1, 2, 0, // event 7
                0, -1, // event 12
                -1, 0, // missing, beyond
                -1, 0, // follower, height
            ]
        );
        assert_eq!(skipped, [] as [usize; 0]);
    }

    /// [`info_map`] with a 4 x 3 grid of 2 layers: tile `100 + cell` on
    /// layer 0, `7` on layer 1 at (1, 1) only, tag 3 at (1, 1), a wall at
    /// (2, 1); event 7 stands on tile (4, 3) off the grid, and event 12 on
    /// (2, 2) is solid.
    fn gridded_info_map() -> MapInfo {
        use crate::map_info::MapGrid;
        let mut tiles: Vec<u32> = (0..12).map(|cell| 100 + cell).collect();
        tiles.extend((0..12).map(|cell| if cell == 5 { 7 } else { 0 }));
        let mut tags = vec![0; 12];
        tags[5] = 3;
        // Layer 0 tags (1, 1) with 2, layer 1 with 3.
        let mut layer_tags = vec![0; 24];
        layer_tags[5] = 2;
        layer_tags[12 + 5] = 3;
        let mut passable = vec![true; 12];
        passable[6] = false;
        let mut map = info_map();
        map.events[1].position = crate::contact::HalfPoint::of_tile(3, 0);
        map.events[1].solid = true;
        map.grid = std::sync::Arc::new(MapGrid {
            size: (4, 3),
            layers: 2,
            tiles,
            tags,
            layer_tags,
            passable,
            tileset: None,
        });
        map
    }

    #[test]
    fn info_reads_map_coordinates() {
        // Header: source 2 (`0x2000`) with the sub-mode in bits 16..20.
        let read = |i: i32, sub_mode: i32, x, y| {
            command(124, &[2_000_000 + i, 0x2000 | (sub_mode << 16), x, y])
        };
        let (values, skipped) = read_info_on(
            gridded_info_map(),
            &[
                read(0, 0, 1, 1),   // terrain tag
                read(1, 0, 0, 0),   // no tag
                read(2, 1, 3, 0),   // event 12 stands there
                read(3, 1, 0, 2),   // nobody
                read(4, 3, 0, 0),   // open
                read(5, 3, 2, 1),   // wall
                read(6, 3, 3, 0),   // solid event
                read(7, 3, 9, 9),   // off the map
                read(8, 8, 1, 1),   // layer 1 tag
                read(9, 9, 1, 1),   // layer 2 tag
                read(10, 10, 1, 1), // no third layer: skipped
                read(11, 2, 2, 1),  // tile only: wall
                read(12, 2, 3, 0),  // tile only: open under a solid event
                read(13, 4, 1, 1),  // top chip: layer 1's
                read(14, 4, 0, 0),  // top chip: layer 0's
                read(15, 5, 1, 1),  // layer 1 chip
                read(16, 6, 1, 1),  // layer 2 chip
                read(17, 7, 1, 1),  // no third layer: skipped
                read(18, 4, 9, 9),  // off the map: the sibling reads' 0
                read(19, 6, -1, 0),
                read(20, 9, 9, 9),
            ],
            21,
        );
        assert_eq!(
            values[..17],
            [3, 0, 12, -1, 0, 1, 1, 1, 2, 3, 0, 1, 0, 7, 100, 105, 7]
        );
        assert_eq!(values[18..], [0, 0, 0]);
        assert_eq!(skipped, [10, 17]);
    }

    #[test]
    fn info_reads_map_coordinates_in_half_tiles_through_references() {
        // `0x0020` halves the coordinates; they are references like any
        // other (`V[90]` is 12, so (12 / 2, ..) is off this 4 x 3 grid).
        let (values, skipped) = read_info_on(
            gridded_info_map(),
            &[
                command(124, &[2_000_000, 0x2000 | (5 << 16) | 0x20, 2, 2]),
                command(124, &[2_000_001, 0x2000 | (5 << 16), 2_000_090, 0]),
            ],
            2,
        );
        // The second tile is off the grid: the chip reads 0.
        assert_eq!(values, [105, 0]);
        assert_eq!(skipped, [] as [usize; 0]);
    }

    /// [`info_map`] resized to a 20 x 15 map of 32 px tiles with the camera
    /// at (64, 32), as CE 40's conversions see it.
    fn screen_info_map() -> MapInfo {
        MapInfo {
            tile_size: 32,
            camera: (64, 32),
            ..info_map()
        }
    }

    #[test]
    fn info_converts_a_screen_point_to_a_tile_with_the_wide_sub_mode_field() {
        // CE 40's headers `0x982000` / `0x992000` (sub-modes 0x98 / 0x99),
        // read at the mouse position held in system variables 71 / 72.
        let mut world = EventWorld {
            map_info: screen_info_map(),
            ..EventWorld::default()
        };
        world.variables.system.insert(71, 100);
        world.variables.system.insert(72, 70);
        let commands = [
            command(124, &[2_000_000, 9_969_664, 9_000_071, 9_000_072]),
            command(124, &[2_000_001, 10_035_200, 9_000_071, 9_000_072]),
            // Half tiles and world pixels, 154 / 155 and 161 / 162.
            command(
                124,
                &[2_000_002, 0x2000 | (0x9a << 16), 9_000_071, 9_000_072],
            ),
            command(
                124,
                &[2_000_003, 0x2000 | (0x9b << 16), 9_000_071, 9_000_072],
            ),
            command(
                124,
                &[2_000_004, 0x2000 | (0xa1 << 16), 9_000_071, 9_000_072],
            ),
            command(
                124,
                &[2_000_005, 0x2000 | (0xa2 << 16), 9_000_071, 9_000_072],
            ),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        let values: Vec<i32> = (0..6)
            .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
            .collect();
        assert_eq!(values, [5, 3, 10, 6, 164, 102]);
        assert_eq!(interpreter.take_unsupported(), []);
    }

    #[test]
    fn info_converts_a_tile_to_its_screen_centre() {
        // CE 40's headers `0x162000` / `0x172000` (sub-modes 0x16 / 0x17),
        // tile units; with `0x20` the arguments are half tiles.
        let mut world = EventWorld {
            map_info: screen_info_map(),
            ..EventWorld::default()
        };
        let commands = [
            command(124, &[2_000_000, 1_449_984, 5, 3]),
            command(124, &[2_000_001, 1_515_520, 5, 3]),
            command(124, &[2_000_002, 1_449_984 | 0x20, 10, 6]),
            command(124, &[2_000_003, 1_515_520 | 0x20, 10, 6]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        let values: Vec<i32> = (0..4)
            .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
            .collect();
        assert_eq!(values, [112, 80, 104, 72]);
        assert_eq!(interpreter.take_unsupported(), []);
    }

    #[test]
    fn info_conversions_follow_the_map_zoom() {
        let mut world = EventWorld {
            map_info: screen_info_map(),
            ..EventWorld::default()
        };
        world.map_zoom.change(160, 120, 200, 0);
        world.variables.system.insert(71, 64);
        world.variables.system.insert(72, 40);
        let commands = [
            command(124, &[2_000_000, 1_449_984, 5, 3]),
            command(124, &[2_000_001, 1_515_520, 5, 3]),
            command(124, &[2_000_002, 9_969_664, 9_000_071, 9_000_072]),
            command(124, &[2_000_003, 10_035_200, 9_000_071, 9_000_072]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        let values: Vec<i32> = (0..4)
            .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
            .collect();
        // Tile (5, 3) is centred at screen (64, 40), and that point is in it.
        assert_eq!(values, [64, 40, 5, 3]);
    }

    /// Collects every warning logged in this process.
    struct WarningLog(std::sync::Mutex<Vec<String>>);

    impl log::Log for WarningLog {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.level() <= log::Level::Warn
        }

        fn log(&self, record: &log::Record<'_>) {
            if let Ok(mut lines) = self.0.lock() {
                lines.push(record.args().to_string());
            }
        }

        fn flush(&self) {}
    }

    static WARNINGS: WarningLog = WarningLog(std::sync::Mutex::new(Vec::new()));

    #[test]
    fn a_skipped_command_logs_a_warning() {
        // The command 124 form CE 40 used to lose without a trace.
        log::set_logger(&WARNINGS).ok();
        log::set_max_level(log::LevelFilter::Warn);
        let unknown = command(124, &[2_000_000, 0x2000 | (0x1f << 16), 77_001, 77_002]);
        let (_, skipped) = read_info_on(screen_info_map(), &[unknown], 1);
        assert_eq!(skipped, [0]);
        let lines = WARNINGS.0.lock().expect("log lock").clone();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("unsupported command 124") && line.contains("77001")),
            "{lines:?}"
        );
    }

    #[test]
    fn info_still_skips_a_sub_mode_the_engine_cannot_read() {
        // Sub-mode 0x1f is outside 0..=30 + 150..=162's modelled set.
        let (values, skipped) = read_info_on(
            screen_info_map(),
            &[command(124, &[2_000_000, 0x2000 | (0x1f << 16), 1, 1])],
            1,
        );
        assert_eq!((values[0], skipped), (0, vec![0]));
    }

    #[test]
    fn info_reads_the_map_size_and_id_with_the_header_bit_common_event_40_sets() {
        // CE 40's `124 [C40, 0x3040, 0]`, `[C44, 0x3040, 15]` and `[C45,
        // 0x3040, 16]` (native click-move notes, section 2) read the map ID
        // and size. Sources 1..3 never read bit 0x40: it changes none of
        // these reads, and Game.exe has no check that rejects a field read
        // with it (`124 [1600012, 12352, 26]` reads a character field).
        let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3040, field]);
        let (values, skipped) = read_info(&[read(0, 0), read(1, 15), read(2, 16), read(3, 14)], 4);
        assert_eq!(values, [3, 20, 15, 7]);
        assert_eq!(skipped, [] as [usize; 0]);
    }

    #[test]
    fn info_reads_system_information() {
        let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
        let (values, skipped) = read_info(
            &[
                read(0, 0),
                read(1, 14),
                read(2, 15),
                read(3, 16),
                read(4, 17),
                read(5, 36),
                // Playing BGS Number: -1 when none plays.
                read(6, 2),
                // Sources 0 and 5..15 write nothing.
                command(124, &[2_000_007, 0x5000, 0]),
            ],
            8,
        );
        assert_eq!(values, [3, 7, 20, 15, -1, 0, -1, 0]);
        assert_eq!(skipped, []);
    }

    #[test]
    fn info_reads_the_mouse() {
        // A mouse-driven game polls the pointer with source 3 fields
        // 7..=13, 20, 21 and 29.
        let map = MapInfo {
            tile_size: 32,
            ..info_map()
        };
        let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
        let fields = [7, 8, 9, 10, 11, 12, 13, 20, 21, 29];
        let commands: Vec<_> = (0..).zip(fields).map(|(i, field)| read(i, field)).collect();
        let run = |mouse: MouseState| {
            let mut world = EventWorld {
                map_info: map.clone(),
                ..EventWorld::default()
            };
            world.variables.system.insert(SYSTEM_SCREEN_WIDTH, 640);
            world.variables.system.insert(SYSTEM_SCREEN_HEIGHT, 480);
            let mut interpreter = EventInterpreter::new();
            interpreter.start(SCOPE, &commands);
            let input = ControlInput::press(InputSnapshot {
                mouse,
                ..InputSnapshot::NONE
            });
            interpreter.resume(input, &mut world);
            let values: Vec<i32> = (0..10)
                .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
                .collect();
            (
                values,
                interpreter.take_unsupported().len(),
                world.mouse_polled,
            )
        };
        // Over map event 7's tile (4, 3): the buttons, wheel, moves, event, the
        // position and "inside".
        let on_event = MouseState {
            x: 4 * 32 + 5,
            y: 3 * 32 + 5,
            left: true,
            right: false,
            middle: true,
            wheel: -2,
            dx: 6,
            dy: -3,
            inside: true,
        };
        let (values, skipped, polled) = run(on_event);
        assert_eq!(values, [1, 0, 1, -2, 6, -3, 7, 133, 101, 1]);
        assert_eq!((skipped, polled), (0, true));
        // Event 12's tile (2, 2), the hero's tile (7, 11), and a tile of no one.
        let at = |tile: (i32, i32)| MouseState {
            x: tile.0 * 32 + 1,
            y: tile.1 * 32 + 1,
            ..MouseState::NONE
        };
        assert_eq!(run(at((2, 2))).0[6], 12);
        assert_eq!(run(at((7, 11))).0[6], 0);
        assert_eq!(run(at((18, 0))).0[6], -1);
        // Outside the window: the position held to the screen, "inside" 0.
        let (values, ..) = run(MouseState {
            x: 700,
            y: -5,
            ..MouseState::NONE
        });
        assert_eq!((values[7], values[8], values[9]), (639, 0, 0));
        // A read of another field is not a read of the mouse.
        assert!(!reads_mouse_info(&read(0, 14)));
        assert!(reads_mouse_info(&read(0, 29)));
    }

    #[test]
    fn info_reads_audio_positions_and_untraced_fields_as_zero() {
        // Map 120's CE 392 reads the BGM position (field 3); the BGS
        // position and the lengths, and the table's other cases, read 0.
        let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
        let fields = [3, 4, 5, 6, 8, 35];
        let commands: Vec<_> = (0..).zip(fields).map(|(i, field)| read(i, field)).collect();
        let (values, skipped) = read_info(&commands, 6);
        assert_eq!(values, [0; 6]);
        assert_eq!(skipped, []);
    }

    #[test]
    fn info_reads_the_caller_and_common_event() {
        // CE 40 called by event 7 reads its caller's ID and its own.
        let body = vec![
            command(124, &[2_000_000, 0x3000, 14]),
            command(124, &[2_000_001, 0x3000, 17]),
            command(124, &[2_000_002, 0x1000, -1, 10]),
        ];
        let mut world = world_with(vec![test_common_event(40, "ce", 0, 0, None, body.clone())]);
        world.map_info = info_map();
        let world = run_to_end(&[command(210, &[500_040, 0])], world);
        let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
        assert_eq!((v(0), v(1), v(2)), (7, 40, 7));
        // A common event a trigger started has no map event: -1.
        let mut world = EventWorld {
            map_info: info_map(),
            ..EventWorld::default()
        };
        let scope = crate::parallel::trigger_scope(3);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(scope, &body);
        interpreter.resume(NONE, &mut world);
        let v = |n| world.variables.get_int(scope, 2_000_000 + n);
        assert_eq!((v(0), v(1), v(2)), (-1, -1, -1));
    }

    /// Images 96 x 64; text 6 px per character, 12 px per line.
    struct TestMetrics;

    impl PictureMetrics for TestMetrics {
        fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
            Some((96, 64))
        }

        fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
            let widest = text.lines.iter().map(|l| l.text.len()).max().unwrap_or(0);
            let lines = text.lines.len();
            (
                u32::try_from(widest * 6).unwrap(),
                u32::try_from(lines * 12).unwrap(),
            )
        }
    }

    #[test]
    fn info_reads_pictures() {
        let mut world = EventWorld {
            metrics: Metrics::new(Rc::new(TestMetrics)),
            ..EventWorld::default()
        };
        world.variables.set_int(SCOPE, 2_000_021, 7);
        let commands = [
            // CE 181: a damage popup, text picture 7 (`V[21]` holds the ID).
            picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
            command(124, &[2_000_000, 0x4000, 2_000_021, 2]),
            command(124, &[2_000_001, 0x4000, 2_000_021, 3]),
            command(124, &[2_000_002, 0x4000, 2_000_021, 9]),
            command(124, &[2_000_003, 0x4000, 2_000_021, 0]),
            // CE 63: a size halved by `/=` (header 0x4400).
            command(121, &[2_000_004, 50, 0, 0]),
            command(124, &[2_000_004, 0x4400, 7, 2]),
            // No picture 8: -1, or 0 for "Picture in Use?".
            command(124, &[2_000_005, 0x4000, 8, 2]),
            command(124, &[2_000_006, 0x4000, 8, 9]),
            // Indirect destination: `V[7]` names `V[30]` (below 1,000,000
            // is `V[n]`), the result clamped to ±999,999.
            command(121, &[2_000_007, 30, 0, 0]),
            command(124, &[2_000_007, 0x4211, 7, 2]),
            // Mouse hover: the pointer (0, 0) is off the picture at (40, 30).
            command(124, &[2_000_008, 0x4000, 7, 8]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
        assert_eq!((v(0), v(1), v(2), v(3)), (24, 12, 1, 40));
        assert_eq!(v(4), 50 / 24);
        assert_eq!((v(5), v(6)), (-1, 0));
        // V[30] = 0 - 24.
        assert_eq!((v(7), v(30)), (30, -24));
        assert_eq!(v(8), 0);
        assert_eq!(interpreter.take_unsupported().len(), 0);
    }

    #[test]
    fn info_field_8_hit_tests_the_picture_at_the_mouse_position() {
        // A text picture "1234" at (40, 30): 24 x 12 pixels, top-left anchor.
        let hover_at = |mouse: (i32, i32), id: i32| {
            let mut world = EventWorld {
                metrics: Metrics::new(Rc::new(TestMetrics)),
                ..EventWorld::default()
            };
            world.variables.system.insert(71, mouse.0);
            world.variables.system.insert(72, mouse.1);
            let commands = [
                picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
                command(124, &[2_000_000, 0x4000, id, 8]),
            ];
            let world = run_to_end(&commands, world);
            world.variables.get_int(SCOPE, 2_000_000)
        };
        assert_eq!(hover_at((40, 30), 7), 1);
        assert_eq!(hover_at((63, 41), 7), 1);
        assert_eq!(hover_at((64, 41), 7), 0);
        assert_eq!(hover_at((63, 42), 7), 0);
        assert_eq!(hover_at((39, 30), 7), 0);
        assert_eq!(hover_at((40, 30), 8), -1, "no picture 8");
    }

    #[test]
    fn free_transform_pictures_take_their_corners_and_read_them_back() {
        use crate::picture::Corners;
        let mut world = EventWorld {
            metrics: Metrics::new(Rc::new(TestMetrics)),
            ..EventWorld::default()
        };
        world.variables.set_int(SCOPE, 2_000_040, 90);
        // Show (header bit 26, file): top-left `[7, 8]` (`V[40]` = 90),
        // top-right `[19, 20]`, bottom-left `[21, 22]`, bottom-right
        // `[23, 24]`; zoom 200 and angle 450 are left alone.
        let mut show = vec![0x0400_0000, 3, 0, 1, 1, 1, 255, 10, 20, 200, 450];
        show.extend([0, 0, 0, 3, 100, 100, 100, 100]);
        show.extend([2_000_040, 30, 20, 120, 100, 120]);
        let read = |dest: i32, field: i32| command(124, &[2_000_000 + dest, 0x4000, 3, field]);
        let mut commands = vec![picture(&show, "Picture/A.png")];
        commands.extend((13..=20).map(|field| read(field, field)));
        commands.extend([read(0, 0), read(1, 1), read(6, 6), read(11, 11)]);
        let world = run_to_end(&commands, world);
        let corners: Corners = [(10, 20), (90, 30), (20, 120), (100, 120)];
        let shown = world.pictures.get(3).unwrap();
        assert_eq!(shown.look.free_transform, Some(corners));
        let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
        let fields: Vec<i32> = (13..=20).map(v).collect();
        assert_eq!(fields, [10, 20, 90, 30, 20, 120, 100, 120]);
        // X and Y: the middle of the corners; angle and zoom untouched.
        assert_eq!((v(0), v(1)), (220 / 4, 290 / 4));
        assert_eq!((v(6), v(11)), (0, 100));

        // A relative move (bit 16) adds to the current corners.
        let mut moved = vec![0x0401_0001, 3, 0, 0, 0, SAME, SAME, -10, 0, SAME, SAME];
        moved.extend([0, 0, 0, 3, 100, 100, 100, 100]);
        moved.extend([0, 5, 0, 0, 10, 10]);
        let world = run_to_end(&[picture(&moved, "")], world);
        assert_eq!(
            world.pictures.get(3).unwrap().look.free_transform,
            Some([(0, 20), (90, 35), (20, 120), (110, 130)])
        );

        // Text pictures do not test the bit: shown as usual.
        let mut text = vec![0x0400_0020, 4, 0, 0, 0, 1, 255, 7, 8, 100, 0];
        text.extend([0; 14]);
        let world = run_to_end(&[picture(&text, "Hi")], world);
        let text = world.pictures.get(4).unwrap();
        assert_eq!((text.look.x, text.look.free_transform), (7, None));
    }

    #[test]
    fn info_reads_the_playing_bgm_number() {
        // CE 188 line 10 keeps the BGM playing before the battle.
        let read = |playing_bgm| {
            let world = EventWorld {
                playing_bgm,
                ..EventWorld::default()
            };
            let world = run_to_end(&[command(124, &[2_000_000, 0x3000, 1])], world);
            world.variables.get_int(SCOPE, 2_000_000)
        };
        assert_eq!(read(Some(12)), 12);
        assert_eq!(read(None), -1);
    }

    #[test]
    fn effects_shift_and_tint_pictures_in_a_range() {
        let mut world = EventWorld::default();
        for id in [21, 22] {
            world.pictures.apply(crate::picture::PictureCommand {
                ids: (id, id),
                delay: 0,
                action: crate::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/A.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
        }
        world.variables.set_int(SCOPE, 2_000_021, 21);
        world.variables.set_int(SCOPE, 2_000_066, 140);
        world.variables.set_int(SCOPE, 2_000_067, 36);
        let commands = [
            // CE 178 "Ally Box: Draw One": HP at its place, instantly.
            command(290, &[32, 0, 2_000_021, 2_000_021, 2_000_066, 2_000_067, 0]),
            // A red damage tint on both pictures.
            command(290, &[16, 0, 22, 21, 200, -100, -100]),
            // A checkpoint does nothing.
            command(99, &[0]),
            // Character effect type 4 changes nothing.
            command(290, &[65, 0, -2, 0, 4, 4, 0]),
            // The map's zoom: 200 % around V[66], 120, at once; a zoom
            // below 1 % is 1 %. Map type 1 does not exist.
            command(290, &[2, 0, 0, 0, 2_000_066, 120, 200]),
            command(290, &[2, 0, 0, 0, 160, 120, -5]),
            command(290, &[18, 0, 0, 0, 160, 120, 100]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
        let picture = |id| world.pictures.get(id).unwrap();
        assert_eq!(picture(21).effects.offset(), (140, 36));
        assert_eq!(picture(22).effects.offset(), (0, 0));
        assert_eq!(picture(21).effects.tint(), [509, -254, -254]);
        assert_eq!(picture(22).effects.tint(), [509, -254, -254]);
        assert_eq!(
            (world.map_zoom.center(), world.map_zoom.percent()),
            ((160, 120), 1)
        );
        let skipped: Vec<(u32, usize)> = interpreter
            .take_unsupported()
            .iter()
            .map(|c| (c.opcode, c.index))
            .collect();
        assert_eq!(skipped, [(290, 6)]);
    }

    #[test]
    fn effects_types_8_to_10_switch_picture_patterns_by_mode() {
        // The UTF-8 3.x game map 151 event 0: `[128, 2, -1510, -1510, 1, 4, 0]` (type 8)
        // and `[144, 5, -1520, -1520, 1, 4, 0]` (type 9); type 10 is the
        // round trip.
        let mut world = EventWorld::default();
        for id in [-1520, -1510, 5] {
            world.pictures.apply(crate::picture::PictureCommand {
                ids: (id, id),
                delay: 0,
                action: crate::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/A.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
        }
        world.variables.set_int(SCOPE, 2_000_010, 3);
        let commands = [
            command(290, &[128, 2, -1510, -1510, 1, 4, 0]),
            command(290, &[144, 5, -1520, -1520, 1, 4, 0]),
            // Operands as references: last pattern from V[10].
            command(290, &[160, 1, 5, 5, 1, 2_000_010, 0]),
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let tour = |world: &mut EventWorld, ticks: usize| {
            let mut seen = Vec::new();
            for _ in 0..ticks {
                world.pictures.tick();
                seen.push(
                    [-1510, -1520, 5].map(|id| world.pictures.get(id).unwrap().shown_pattern()),
                );
            }
            seen
        };
        let seen = tour(&mut world, 12);
        // One (interval 2) stops at 4, Loop (interval 5) is on 2 after the
        // 5th tick and 3 after the 10th, Round Trip (interval 1) bounces
        // between 1 and 3.
        assert_eq!(seen[0], [1, 1, 2]);
        assert_eq!(seen[1], [2, 1, 3]);
        assert_eq!(seen[4], [3, 2, 2]);
        assert_eq!(seen[11], [4, 3, 1]);
    }

    #[test]
    fn effects_type_7_pulses_the_pictures_in_its_range_only() {
        // CE 40's click-move marker: `[112, 10, 1600090, 1600090, 12, 12, 2]`.
        // CE 40 line 172: the picture ID is the event's own `C[90]`.
        let marker = test_common_event(
            40,
            "Click move",
            0,
            0,
            None,
            vec![
                command(121, &[1_600_090, 7, 0, 0]),
                command(290, &[112, 10, 1_600_090, 1_600_090, 12, 12, 2]),
            ],
        );
        let mut world = world_with(vec![marker]);
        for id in [6, 7] {
            world.pictures.apply(crate::picture::PictureCommand {
                ids: (id, id),
                delay: 0,
                action: crate::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/A.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
        }
        let commands = [command(210, &[500_040, 0])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        for _ in 0..10 {
            world.pictures.tick();
        }
        let delta = |id| world.pictures.get(id).unwrap().effects.zoom_delta();
        assert_eq!(delta(7), (12.0, 12.0));
        assert_eq!(delta(6), (0.0, 0.0));
        // Type 29 is not decoded.
        let commands = [command(290, &[464, 10, 7, 7, 12, 12, 2])];
        assert_eq!(skipped_running(&mut world, &commands), [(290, 0)]);
    }

    #[test]
    fn effects_type_4_zooms_the_pictures_in_its_range_about_a_point() {
        // `[header, duration, first, last, X, Y, percent]`, header `0x40`.
        let mut world = EventWorld::default();
        for id in [6, 7, 8] {
            world.pictures.apply(crate::picture::PictureCommand {
                ids: (id, id),
                delay: 0,
                action: crate::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/A.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
        }
        let commands = [command(290, &[64, 10, 8, 7, 160, 120, 300])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let zoom = |world: &EventWorld, id| world.pictures.get(id).unwrap().effects.zoom();
        assert_eq!(zoom(&world, 6), None, "outside the range");
        for _ in 0..10 {
            world.pictures.tick();
        }
        let wanted = Some(crate::picture_effect::ZoomLook {
            centre: (160, 120),
            percent: 300,
        });
        assert_eq!(zoom(&world, 7), wanted);
        assert_eq!(zoom(&world, 8), wanted);
        assert_eq!(zoom(&world, 6), None);
    }

    #[test]
    fn every_effect_type_takes_a_duration_divided_by_the_frame_step() {
        // Game.exe divides a duration of 2 or more by the frame step
        // before any type reads it (spec 21.2); 0 and 1 are left alone.
        let zoom_percent = |frame_step: u32, duration: i32, ticks: usize| {
            let mut world = EventWorld::default();
            world.pictures.apply(crate::picture::PictureCommand {
                ids: (7, 7),
                delay: 0,
                action: crate::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/A.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
            world.frame_step = frame_step;
            let commands = [command(290, &[64, duration, 7, 7, 160, 120, 300])];
            assert_eq!(skipped_running(&mut world, &commands), []);
            (0..ticks).for_each(|_| world.pictures.tick());
            world
                .pictures
                .get(7)
                .unwrap()
                .effects
                .zoom()
                .map(|zoom| zoom.percent)
        };
        assert_eq!(zoom_percent(1, 10, 5), Some(200), "halfway at full speed");
        assert_eq!(zoom_percent(2, 10, 5), Some(300), "done after 10 / 2");
        assert_eq!(zoom_percent(2, 10, 4), Some(260));
        assert_eq!(zoom_percent(4, 10, 2), Some(300), "10 / 4 = 2");
        assert_eq!(zoom_percent(2, 1, 1), Some(300), "1 is not divided");
    }

    #[test]
    fn auto_pattern_intervals_of_two_or_more_are_divided_by_the_frame_step() {
        let mut world = EventWorld::default();
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (5, 5),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
        world.frame_step = 2;
        // 5 / 2 = 2 frames between changes.
        let commands = [command(290, &[144, 5, 5, 5, 1, 4, 0])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let mut seen = Vec::new();
        for _ in 0..4 {
            world.pictures.tick_measured_by(None, 2);
            seen.push(world.pictures.get(5).unwrap().shown_pattern());
        }
        assert_eq!(seen, [1, 2, 2, 3]);
        // An interval of 1 is not divided (and not made 0).
        let commands = [command(290, &[144, 1, 5, 5, 1, 4, 0])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        world.pictures.tick_measured_by(None, 2);
        assert_eq!(world.pictures.get(5).unwrap().shown_pattern(), 2);
    }

    #[test]
    fn command_290_target_3_is_supported() {
        let mut world = EventWorld::default();
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (4, 4),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
        // A shift and a tint, then the UTF-8 3.x game CE 349's reset of every picture.
        let commands = [
            command(290, &[32, 0, 4, 4, 30, 20, 0]),
            command(290, &[16, 0, 4, 4, 200, -100, -100]),
            command(290, &[3, 0, 0, 0, 0, 0, 0]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
        let effects = &world.pictures.get(4).unwrap().effects;
        assert_eq!((effects.offset(), effects.tint()), ((0, 0), [0; 3]));
        assert_eq!(interpreter.take_unsupported(), []);
    }

    #[test]
    fn call_depth_limit_does_not_report_unsupported_opcode() {
        // CE 5 adds 1 to V0 and calls itself, past the call depth limit.
        let recurse = test_common_event(
            5,
            "Recurse",
            0,
            0,
            None,
            vec![add(0, 1), command(210, &[500_005, 0])],
        );
        let (mut interpreter, mut world) = run(&[command(210, &[500_005, 0])]);
        world.common_events = crate::common_event::CommonEvents::new(&[recurse]);
        for _ in 0..10 {
            if interpreter.resume(NONE, &mut world).is_some() {
                break;
            }
        }
        assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
        assert_eq!(interpreter.take_unsupported(), []);
    }

    /// Runs `commands` in `SCOPE` to the end; returns the skipped
    /// commands' `(opcode, index)`.
    fn skipped_running(world: &mut EventWorld, commands: &[EventCommand]) -> Vec<(u32, usize)> {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        while interpreter.resume(NONE, world) != Some(InterpreterSignal::Completed) {}
        interpreter
            .take_unsupported()
            .iter()
            .map(|c| (c.opcode, c.index))
            .collect()
    }

    #[test]
    fn screen_shake_commands_start_and_stop() {
        let mut world = EventWorld::default();
        // SampleMapA event 14 line 16: strength 4, speed 4, mode 0
        // (vertical), 30 frames.
        assert_eq!(skipped_running(&mut world, &[command(280, &[68, 30])]), []);
        world.screen_shake.tick();
        world.screen_shake.tick();
        assert_eq!(world.screen_shake.offset(16), (0, 25));
        // Mode 1 shakes horizontally beside it; its frames are a reference.
        world.variables.set_int(SCOPE, 2_000_003, 30);
        let horizontal = command(280, &[0x144, 2_000_003]);
        assert_eq!(skipped_running(&mut world, &[horizontal]), []);
        world.screen_shake.tick();
        assert_eq!(world.screen_shake.offset(16), (12, 12));
        // Mode 2 stops both: each settles back to 0. Mode 3 does nothing.
        let stop = command(280, &[0x200]);
        assert_eq!(
            skipped_running(&mut world, &[stop, command(280, &[0x344, 30])]),
            [(280, 1)]
        );
        for _ in 0..3 {
            world.screen_shake.tick();
        }
        assert!(world.screen_shake.is_still());
    }

    #[test]
    fn character_graphic_expands_its_name_and_other_types_are_accepted() {
        // The UTF-8 3.x game's map 8 event 8: `[801, 0, -2, 0, 0, 0, 0]`, type 50 with
        // the sheet in `str_args`.
        let mut world = EventWorld::default();
        world.variables.globals.insert(5, 3);
        let graphic = |name: &str, target| EventCommand {
            str_args: vec![WolfString::new(name)],
            ..command(290, &[801, 0, target, 0, 0, 0, 0])
        };
        let commands = [
            graphic("CharaChip/Mask.png", -2),
            graphic("CharaChip/Npc\\v[5].png", 4),
            graphic("", -1),
            // Types 4, 6, 17, 49, 51, 52 and 53: accepted, nothing changes.
            command(290, &[0x41, 0, -2, 0, 0, 0, 0]),
            command(290, &[0x61, 0, -2, 0, 0, 0, 0]),
            command(290, &[0x111, 0, -2, 0, 0, 0, 0]),
            command(290, &[0x311, 0, -2, 0, 0, 0, 0]),
            command(290, &[0x331, 0, -2, 0, 0, 0, 0]),
            command(290, &[0x341, 0, -2, 0, 0, 0, 0]),
            command(290, &[0x351, 0, -2, 0, 0, 0, 0]),
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let changes: Vec<_> = world
            .character_changes
            .iter()
            .map(|request| (request.target, request.change.clone()))
            .collect();
        let no_op = |_| (RouteTarget::Hero, CharacterChange::NoOp);
        let mut expected = vec![
            (
                RouteTarget::Hero,
                CharacterChange::Graphic("CharaChip/Mask.png".to_owned()),
            ),
            (
                RouteTarget::Event(4),
                CharacterChange::Graphic("CharaChip/Npc3.png".to_owned()),
            ),
            (
                RouteTarget::Event(SCOPE.event_id),
                CharacterChange::Graphic(String::new()),
            ),
        ];
        expected.extend((0..7).map(no_op));
        assert_eq!(changes, expected);
    }

    #[test]
    fn character_changes_read_their_arguments_as_game_exe_does() {
        use CharacterChange::{Facing, MoveFrequency, MoveSpeed, Option, PixelMove, WalkingPose};
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_017, -3);
        world.variables.set_int(SCOPE, 2_000_018, 7);
        let commands = [
            // CE 39 line 130: pixel movement by references.
            command(290, &[113, 0, -2, 0, 2_000_017, 2_000_018, 0]),
            // CE 39 line 160: the walking pose, on the hero and a follower.
            command(290, &[129, 0, -2, 0, 1, 0, 0]),
            command(290, &[129, 0, -3, 0, 1, 0, 0]),
            // Facing left; 5 and 10 change nothing.
            command(290, &[145, 0, 4, 0, 4, 0, 0]),
            command(290, &[145, 0, 4, 0, 5, 0, 0]),
            command(290, &[145, 0, 4, 0, 10, 0, 0]),
            // CE 39 line 140: fixed direction. Types 8 and 10..=14 take
            // int_args[4] as it is, clamped: V[17] reads 1, -4 reads 0.
            command(290, &[193, 0, -2, 0, 1, 0, 0]),
            command(290, &[209, 0, -1, 0, 2_000_017, 0, 0]),
            command(290, &[161, 0, -1, 0, -4, 0, 0]),
            // Speed and frequency resolve, clamped to 0..=6.
            command(290, &[241, 0, -2, 0, 2_000_018, 0, 0]),
            command(290, &[257, 0, -2, 0, 2_000_017, 0, 0]),
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let this = RouteTarget::Event(SCOPE.event_id);
        let changes: Vec<_> = world
            .character_changes
            .iter()
            .map(|request| (request.target, request.change.clone()))
            .collect();
        assert_eq!(
            changes,
            [
                (RouteTarget::Hero, PixelMove { x: -3, y: 7 }),
                (RouteTarget::Hero, WalkingPose(true)),
                (RouteTarget::Event(4), Facing(Direction::Left)),
                (
                    RouteTarget::Hero,
                    Option {
                        option: page_options::FIXED_DIRECTION,
                        on: true
                    }
                ),
                (
                    this,
                    Option {
                        option: page_options::PASS_THROUGH,
                        on: true
                    }
                ),
                (
                    this,
                    Option {
                        option: page_options::IDLE_ANIMATION,
                        on: false
                    }
                ),
                (RouteTarget::Hero, MoveSpeed(6)),
                (RouteTarget::Hero, MoveFrequency(0)),
            ]
        );
    }

    #[test]
    fn command_126_sets_the_key_permissions() {
        let mut world = EventWorld::default();
        let commands = [command(126, &[496]), command(126, &[0x2000_0001])];
        assert_eq!(skipped_running(&mut world, &commands), [(126, 1)]);
        assert!(!world.key_permissions.movement.left);
        assert!(world.key_permissions.key_input.left);
        assert_eq!(skipped_running(&mut world, &[command(126, &[240])]), []);
        assert_eq!(world.key_permissions, KeyPermissions::default());
    }

    #[test]
    fn command_126_mode_one_switches_devices_without_a_skip() {
        let mut world = EventWorld::default();
        let commands = [
            command(126, &[0x1000_0100, 165]),
            command(126, &[0x1000_0100, 167]),
            command(126, &[0x1000_0101]),
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let keys = world.key_permissions.key_input;
        assert!(!keys.dik[65] && !keys.dik[67] && keys.dik[66]);
        assert!(!keys.mouse && keys.pad);
        // A variable reference names the key: the 2_000_000 range is the
        // event's own variables.
        world.variables.set_int(SCOPE, 2_000_001, 150);
        let commands = [command(126, &[0x1000_0100, 2_000_001])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert!(!world.key_permissions.key_input.dik[50]);
        let commands = [
            command(126, &[0x1000_0000, -1]),
            command(126, &[0x1000_0003]),
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(world.key_permissions, KeyPermissions::default());
    }

    #[test]
    fn command_125_keeps_the_click_move_flags() {
        let mut world = EventWorld::default();
        assert_eq!(world.click_move, None);
        assert_eq!(skipped_running(&mut world, &[command(125, &[1])]), []);
        assert_eq!(world.click_move, Some(1));
        assert_eq!(skipped_running(&mut world, &[command(125, &[0])]), []);
        assert_eq!(world.click_move, Some(0));
    }

    #[test]
    fn command_241_asks_for_the_tileset() {
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_004, 3);
        assert_eq!(skipped_running(&mut world, &[command(241, &[1])]), []);
        assert_eq!(world.tileset_request, Some(1));
        let commands = [command(241, &[2_000_004])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(world.tileset_request, Some(3));
        // A negative ID names no tileset: skipped, nothing requested.
        world.tileset_request = None;
        let commands = [command(241, &[-1])];
        assert_eq!(skipped_running(&mut world, &commands), [(241, 0)]);
        assert_eq!(world.tileset_request, None);
    }

    #[test]
    fn extended_picture_effect_kinds_are_accepted() {
        let mut world = EventWorld::default();
        let show = picture(&[0x20, 1, 0, 0, 0, 1, 255, 40, 30], "x");
        // The UTF-8 3.x game: kinds 16 (Map 1 event 36), 14 (CE 400) and 21 (Map 136),
        // and the others of 11..=27.
        let mut commands = vec![show];
        commands.extend((11..=27).map(|kind| command(290, &[kind << 4, 0, 1, 1, 255, 0, 0])));
        assert_eq!(skipped_running(&mut world, &commands), []);
        let mut found = |kind: i32| {
            let command = command(290, &[kind << 4, 3, 1, 1, 255, 0, 0]);
            let scope = Scope {
                vars: &mut world.variables,
                common_selves: &mut CommonSelves::default(),
                current_common_event: None,
                event: SCOPE,
                dbs: &mut world.databases,
            };
            effect_command(&command, &scope, 1).map(|picture| picture.action)
        };
        assert_eq!(found(16), Some(PictureAction::Effect(PictureEffect::NoOp)));
        assert_eq!(
            found(14),
            Some(PictureAction::Effect(PictureEffect::Extended {
                kind: 14,
                value: 255,
                duration: 3,
            }))
        );
        assert!(found(29).is_none());
    }

    #[test]
    fn scope_reads_and_writes_another_common_events_self_variables() {
        let mut vars = VariableStore::new();
        let mut selves = CommonSelves::default();
        let mut dbs = Databases::default();
        // Running CE 217, as the Title's line 69 does.
        let mut scope = Scope {
            vars: &mut vars,
            common_selves: &mut selves,
            current_common_event: Some(217),
            event: SCOPE,
            dbs: &mut dbs,
        };
        // CE 218's string slot 5 is unwritten: the empty string.
        assert_eq!(scope.get_string(15_021_805), Some(String::new()));
        assert!(scope.set_string(15_021_805, "Title"));
        assert_eq!(scope.get_string(15_021_805).as_deref(), Some("Title"));
        // Numbers and strings do not cross: a string slot is no number, a
        // number slot no string.
        assert_eq!(scope.get_int(15_021_805), 0);
        assert!(!scope.set_int(15_021_805, 4));
        assert!(!scope.set_string(15_025_103, "x"));
        assert_eq!(scope.get_string(15_025_103), None);
        // CE 251's slot 3.
        assert!(scope.set_int(15_025_103, 42));
        assert_eq!(scope.get_int(15_025_103), 42);
        // The running event's own set is separate (`1_600_000 + n`).
        assert_eq!(scope.get_int(1_600_003), 0);
        assert!(scope.set_int(1_600_003, 9));
        assert_eq!(scope.get_int(1_600_003), 9);
        assert_eq!(scope.get_int(15_021_703), 9);
        // The event reference names the same set as the relative one.
        assert_eq!(scope.get_int(15_021_703), scope.get_int(1_600_003));
        assert_eq!(selves.get(218).map(|c| c.string(5)), Some("Title"));
        assert_eq!(selves.int(251, 3), 42);
        assert_eq!(selves.int(217, 3), 9);
        // A map event has no set of its own, but still reaches others'.
        let mut scope = Scope {
            vars: &mut vars,
            common_selves: &mut selves,
            current_common_event: None,
            event: SCOPE,
            dbs: &mut dbs,
        };
        assert_eq!(scope.get_int(1_600_003), 0);
        assert!(!scope.set_int(1_600_003, 1));
        assert_eq!(scope.get_int(15_025_103), 42);
        assert_eq!(scope.get_string(15_021_805).as_deref(), Some("Title"));
    }

    #[test]
    fn scope_expands_xy_array_codes_from_the_numbered_and_named_arrays() {
        use crate::xy_array::XyTarget;
        let mut vars = VariableStore::new();
        let mut selves = CommonSelves::default();
        let mut dbs = Databases::default();
        let numbered = XyTarget::Numeric(3);
        let named = XyTarget::Named("Route".to_owned());
        dbs.xy_arrays.array_mut(&numbered).set(2, 0, 11);
        dbs.xy_arrays.array_mut(&numbered).set(2, 1, -4);
        dbs.xy_arrays.array_mut(&named).set(0, 0, 5);
        let scope = Scope {
            vars: &mut vars,
            common_selves: &mut selves,
            current_common_event: None,
            event: SCOPE,
            dbs: &mut dbs,
        };
        let value = |name: &str, arg: &str| scope.value(name, arg);
        assert_eq!(value("xy", "3:2:0").as_deref(), Some("11"));
        assert_eq!(value("xy", "3:2:1").as_deref(), Some("-4"));
        // A cell never written reads 0, so does an array never made.
        assert_eq!(value("xy", "3:2:2").as_deref(), Some("0"));
        assert_eq!(value("xy", "9:0:0").as_deref(), Some("0"));
        // Without a row the whole column comes, one row to a line.
        assert_eq!(value("xy", "3:2").as_deref(), Some("11\n-4"));
        assert_eq!(value("xy", "3:7").as_deref(), Some(""));
        // The named store is its own namespace.
        assert_eq!(value("xyN", "Route:0:0").as_deref(), Some("5"));
        assert_eq!(value("xyN", "3:2:0").as_deref(), Some("0"));
        assert_eq!(value("xyN", "Route:0").as_deref(), Some("5"));
        // With the array alone, the matrix: columns by tabs, rows by lines.
        assert_eq!(value("xy", "3").as_deref(), Some("0\t0\t11\n0\t0\t-4"));
        assert_eq!(value("xyN", "Route").as_deref(), Some("5"));
        assert_eq!(value("xy", "9").as_deref(), Some(""), "never made");
        // Malformed arguments stay as written.
        assert_eq!(value("xy", "a"), None);
        assert_eq!(value("xy", "a:b:c"), None);
        assert_eq!(value("xy", "3:1:2:3"), None);
        // Through the text expander, beside other codes.
        assert_eq!(
            expand_values(r"\xy[3:2:0]/\xyN[Route:0:0]", |n, a| scope.value(n, a)),
            "11/5"
        );
    }

    #[test]
    fn scope_reads_a_random_reference_and_refuses_to_write_it() {
        let mut vars = VariableStore::new();
        let mut selves = CommonSelves::default();
        let mut dbs = Databases::default();
        let mut scope = Scope {
            vars: &mut vars,
            common_selves: &mut selves,
            current_common_event: None,
            event: SCOPE,
            dbs: &mut dbs,
        };
        assert_eq!(scope.get_int(8_000_000), 0);
        assert!((0..200).all(|_| (0..=3).contains(&scope.get_int(8_000_003))));
        assert!(!scope.set_int(8_000_003, 9));
        assert!((0..200).all(|_| (0..=3).contains(&scope.get_int(8_000_003))));
    }

    #[test]
    fn character_effect_commands_name_their_characters() {
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_004, 12);
        let commands = [
            // SampleMapA event 14 lines 4 and 7, on the event itself.
            command(290, &[1, 40, -1, 0, 100, 100, 100]),
            command(290, &[17, 1, -1, 0, 2, 0, 100]),
            // The hero, frames from V[4]; map event 7.
            command(290, &[1, 2_000_004, -2, 0, -150, 0, 50]),
            command(290, &[17, 0, 7, 0, 0, 3, 2]),
            // Below -7 names nobody: nothing happens.
            command(290, &[1, 5, -8, 0, 0, 0, 0]),
            // The followers are not simulated: nothing happens.
            command(290, &[1, 5, -3, 0, 0, 0, 0]),
            // The UTF-8 3.x game map 151 event 4: Blink A (type 2) and Blink B (type 3,
            // interval 0 = off) on the hero; the colour from V[4] too.
            command(290, &[33, 5, -2, 0, -40, -40, -35]),
            command(290, &[49, 0, -2, 0, -30, -30, 2_000_004]),
            // Type 4 is accepted and changes nothing.
            command(290, &[65, 5, -2, 0, 4, 4, 0]),
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        let this = RouteTarget::Event(SCOPE.event_id);
        assert_eq!(
            world.character_effects,
            [
                CharacterEffectRequest {
                    target: this,
                    effect: CharacterEffect::Flash {
                        color: [100; 3],
                        frames: 40,
                    },
                },
                CharacterEffectRequest {
                    target: this,
                    effect: CharacterEffect::Shake {
                        x: 2,
                        y: 0,
                        times: 100,
                        half_period: 1,
                    },
                },
                CharacterEffectRequest {
                    target: RouteTarget::Hero,
                    effect: CharacterEffect::Flash {
                        color: [-150, 0, 50],
                        frames: 12,
                    },
                },
                CharacterEffectRequest {
                    target: RouteTarget::Event(7),
                    effect: CharacterEffect::Shake {
                        x: 0,
                        y: 3,
                        times: 2,
                        half_period: 0,
                    },
                },
                CharacterEffectRequest {
                    target: RouteTarget::Hero,
                    effect: CharacterEffect::Blink {
                        color: [-40, -40, -35],
                        interval: 5,
                        auto_flash: false,
                    },
                },
                CharacterEffectRequest {
                    target: RouteTarget::Hero,
                    effect: CharacterEffect::Blink {
                        color: [-30, -30, 12],
                        interval: 0,
                        auto_flash: true,
                    },
                },
            ]
        );
    }

    #[test]
    fn unsupported_commands_are_reported_once_per_place() {
        let inner = test_common_event(
            5,
            "inner",
            0,
            0,
            None,
            vec![command(222, &[]), command(103, &[]), command(0, &[])],
        );
        let mut world = world_with(vec![inner]);
        let commands = [
            command(210, &[500_005, 0]),
            command(210, &[500_005, 0]),
            command(999, &[1, 2]),
            command(150, &[0x0400_0000, 1]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        let skipped: Vec<(u32, Option<u32>, usize)> = interpreter
            .take_unsupported()
            .into_iter()
            .map(|u| (u.opcode, u.common_event, u.index))
            .collect();
        assert_eq!(skipped, [(222, Some(5), 0), (999, None, 2), (150, None, 3)]);
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        assert!(
            interpreter.take_unsupported().is_empty(),
            "already reported"
        );
    }

    fn label(opcode: u32, name: &str) -> EventCommand {
        EventCommand {
            str_args: vec![WolfString::new(name)],
            ..command(opcode, &[])
        }
    }

    #[test]
    fn jumps_go_to_the_named_label() {
        // CE 63 "Message Window": "Return Point \cself[40]".
        let body = vec![
            command(121, &[1_600_040, 2, 0, 0]),
            label(213, "Return Point \\cself[40]"),
            label(212, "Return Point 1"),
            message("one"),
            label(212, "Return Point 2"),
            message("two"),
        ];
        let events = vec![test_common_event(63, "window", 0, 0, None, body)];
        assert_eq!(
            messages_with(&[command(210, &[500_063, 0])], world_with(events)),
            ["two"]
        );
        // Backward out of a loop: the loop is left behind.
        let commands = [
            label(212, "top"),
            command(121, &[2_000_000, 1, 0, 0x100]),
            command(170, &[]),
            at(1, command(111, &[1, 2_000_000, 3, 4])),
            at(1, command(401, &[1])),
            at(2, label(213, "top")),
            at(1, command(499, &[])),
            at(1, command(171, &[])),
            command(498, &[]),
            message("done"),
        ];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 3);
        // A missing label is skipped and reported.
        let (mut interpreter, mut world) = run(&[label(213, "nowhere"), message("on")]);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("on"));
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    /// `loop` around a subroutine call shaped like CE 86 "Update Shop
    /// Internal Data" (lines 18..76, 72 → 179, 299 → 73): out of the loop
    /// to a label after it, then back in.
    fn subroutine_loop(opener: EventCommand) -> Vec<EventCommand> {
        vec![
            opener,
            at(1, add(0, 1)),
            // V0 >= 3: break.
            at(1, command(111, &[1, 2_000_000, 3, 1])),
            at(1, command(401, &[1])),
            at(2, command(171, &[])),
            at(1, command(499, &[])),
            at(1, label(213, "sub")),
            at(1, label(212, "back")),
            at(1, add(2, 1)),
            command(498, &[]),
            message("done"),
            command(172, &[]),
            label(212, "sub"),
            add(1, 1),
            label(213, "back"),
        ]
    }

    #[test]
    fn jumps_back_into_a_loop_enter_it_again() {
        // Game.exe pops the loop on the way out and pushes it on
        // the way back: a 170 loops on, and the shop lists every row.
        let (mut interpreter, mut world) = run(&subroutine_loop(command(170, &[])));
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [3, 2, 2]);
        // A 179 entered by a jump has count 0: its `498` ends it, whatever
        // passes it had left.
        let (mut interpreter, mut world) = run(&subroutine_loop(command(179, &[5])));
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [1, 1, 1]);
        // Jumps within one loop leave it alone.
        let commands = [
            command(179, &[2]),
            at(1, label(213, "skip")),
            at(1, add(0, 1)),
            at(1, label(212, "skip")),
            at(1, add(1, 1)),
            command(498, &[]),
            message("done"),
        ];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        assert_eq!([v(&world, 0), v(&world, 1)], [0, 2]);
    }

    #[test]
    fn missing_labels_are_skipped() {
        let (mut interpreter, mut world) = run(&[label(213, "nowhere"), message("on")]);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("on"));
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    #[test]
    fn variable_ranges_cover_dest_to_dest_plus_n() {
        // CE 85: "X, Y, width, height" in tenths, divided by 10.
        let mut world = EventWorld::default();
        for (i, v) in [100, 250, 3_000, 75, 9].into_iter().enumerate() {
            world
                .variables
                .set_int(SCOPE, 2_000_022 + i32::try_from(i).unwrap(), v);
        }
        let world = run_to_end(&[command(121, &[2_000_022, 10, 0, 0x10400, 3])], world);
        let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
        assert_eq!([v(22), v(23), v(24), v(25), v(26)], [10, 25, 300, 7, 9]);
        // Random per variable: CE 74 adds 0..=9 to ten growth rates.
        let world = run_to_end(
            &[command(121, &[2_000_033, 0, 9, 0x16100, 9])],
            EventWorld::default(),
        );
        let rolled: Vec<i32> = (33..=42)
            .map(|n| world.variables.get_int(SCOPE, 2_000_000 + n))
            .collect();
        assert!(rolled.iter().all(|r| (0..=9).contains(r)));
        assert_eq!(world.variables.get_int(SCOPE, 2_000_043), 0);
    }

    #[test]
    fn command_211_targets() {
        use EventTarget::{CommonEvent, MapEvent};
        // Map events below 500,000; negative IDs name none.
        assert_eq!(event_target(7, None, 10), MapEvent(7));
        assert_eq!(event_target(-1, Some(3), 10), EventTarget::None);
        // Common events by ID, not checked against the list.
        assert_eq!(event_target(500_004, None, 10), CommonEvent(4));
        assert_eq!(event_target(599_999, None, 10), CommonEvent(99_999));
        // Relative: 600100 is the running common event (CE 126 opens the
        // menu with 600101, its next one); clamped into the list.
        assert_eq!(event_target(600_101, Some(126), 200), CommonEvent(127));
        assert_eq!(event_target(600_100, Some(126), 200), CommonEvent(126));
        assert_eq!(event_target(600_000, Some(5), 200), CommonEvent(0));
        assert_eq!(event_target(600_150, Some(190), 200), CommonEvent(199));
        // Outside a common event the running one is -1.
        assert_eq!(event_target(600_101, None, 200), CommonEvent(0));
        assert_eq!(event_target(600_103, None, 200), CommonEvent(2));
        // No common events: the clamp gives -1, and `% 500000` 499999.
        assert_eq!(event_target(600_101, None, 0), CommonEvent(499_999));
        assert_eq!(event_target(i32::MAX, Some(1), 3), CommonEvent(2));
    }

    #[test]
    fn erase_event_targets_and_frames() {
        // `173 [V0, V1]`: the target and frames resolve; negative frames
        // count as 0; the turn ends after an erase of another event.
        let mut world = EventWorld::default();
        world.variables.globals.insert(0, 12);
        world.variables.globals.insert(1, -5);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[
                command(OPCODE_ERASE_EVENT, &[2_000_000, 2_000_001]),
                command(OPCODE_ERASE_EVENT, &[2_000_001, 4]),
                command(OPCODE_ERASE_EVENT, &[-1, 30]),
                add(0, 1),
            ],
        );
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(
            world.erase_requests,
            [EraseRequest {
                event_id: 12,
                frames: 0,
                map_id: None
            }]
        );
        // A negative resolved target names no event.
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(world.erase_requests.len(), 1);
        // -1 is the running event, which ends there.
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(
            world.erase_requests[1],
            EraseRequest {
                event_id: SCOPE.event_id,
                frames: 30,
                map_id: Some(SCOPE.map_id)
            }
        );
        assert_eq!(v(&world, 0), 12, "ended before the 121");
    }

    #[test]
    fn erasing_itself_without_a_map_event_holds_the_command() {
        // A common event a trigger started has no map event (is
        // -1): Game.exe runs the command again each frame.
        let erase = test_common_event(4, "Erase", 0, 0, None, vec![command(173, &[-1, 0])]);
        let events = CommonEvents::new(&[erase]);
        let mut world = EventWorld {
            common_events: events.clone(),
            ..EventWorld::default()
        };
        let mut interpreter = EventInterpreter::new();
        let scope = EventScope {
            map_id: 1,
            event_id: NO_MAP_EVENT,
        };
        interpreter.start_common(scope, events.get(4).unwrap());
        for _ in 0..3 {
            assert_eq!(interpreter.resume(NONE, &mut world), None);
        }
        assert!(interpreter.is_running());
        assert!(world.erase_requests.is_empty());
        assert_eq!(interpreter.take_unsupported().len(), 1, "reported once");
    }

    #[test]
    fn sound_command_forms_of_the_trace() {
        // BGS on channel `int_args[8]`, SE delay `[1]` / channel
        // `[6]` / pan `[7]`, stops by row -1, settings byte 39, actions
        // 1..3 doing nothing the engine models.
        let sound = |args: &[i32], file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, args)
        };
        let commands = [
            // BGS file on channel 3, fade 20, start 500 ms, pan -255.
            sound(
                &[0x0200_0010, 20, 0, 500, 70, 0, 0, -255, 3],
                "BGS/rain.ogg",
            ),
            // BGS row 0xFFFF on channel -1: stop every channel over 5.
            sound(&[0x00FF_FF10, 5, 0, 0, 0, 0, 0, 0, -1], ""),
            // SE file, delay `C`-like 4 frames, channel 2, pan 255; volume
            // 0 under settings byte 39.
            sound(
                &[0x0200_0020, 4, 0, 0, 0, 0, 2, 255],
                "SE/Effect_Healing1_panop.ogg",
            ),
            // SE row -1 by `int_args[2]`: stop channel 2 after 1 frame.
            sound(&[0x0100_0020, 1, -1, 0, 0, 0, 2], ""),
            // Preload, free, unload: nothing to do, not skipped.
            sound(&[0x0200_0021, 0, 0, 0, 100, 100], "SE/a.ogg"),
            sound(&[0x0100_0022, 0, -1, 0], ""),
            sound(&[0x0000_0003, 0, 0, 0], ""),
            // A BGM row below -1 changes nothing.
            sound(&[0x0100_0000, 0, -5, 0], ""),
        ];
        let (mut interpreter, mut world) = run(&commands);
        world.zero_volume_is_full = true;
        interpreter.resume(NONE, &mut world);
        assert_eq!(
            world.audio_requests,
            [
                AudioRequest::Bgs {
                    channel: 3,
                    change: BgmChange::Play {
                        file: "BGS/rain.ogg".into(),
                        volume: 70,
                        pitch: 100,
                        fade: 20,
                        start: 500,
                        loop_start: 0,
                        pan: -255,
                    },
                },
                AudioRequest::Bgs {
                    channel: -1,
                    change: BgmChange::Stop { fade: 5 },
                },
                AudioRequest::StopSounds {
                    channel: 2,
                    delay: 1
                },
            ]
        );
        assert_eq!(
            interpreter.take_sounds(),
            [SoundEffect {
                delay: 4,
                channel: 2,
                ..SoundEffect::from_percents("SE/Effect_Healing1_panop.ogg".into(), 100, 100, 1.0)
            }]
        );
        assert!(interpreter.take_unsupported().is_empty());
        // Without byte 39 a volume of 0 stays 0; pitch 0 reads 100 anyway.
        let (mut interpreter, mut world) = run(&[sound(&[0x0200_0020, 0, 0, 0, 0, 0], "SE/a.ogg")]);
        interpreter.resume(NONE, &mut world);
        let quiet = interpreter.take_sounds();
        assert_eq!((quiet[0].volume, quiet[0].pitch), (0.0, 1.0));
    }

    #[test]
    fn database_sound_rows_play_at_full_without_settings_byte_39() {
        // SE list row 2 stores volume 0 and pitch 0, which read 100 %
        // whatever `zero_volume_is_full` says (it only governs the literal
        // volume of command 140).
        let row = EventCommand {
            str_args: vec![WolfString::new("")],
            ..command(140, &[0x0100_0020, 0, 2, 0, 0, 0])
        };
        let (mut interpreter, mut world) = run(&[row]);
        world.databases.system = Some(crate::test_support::test_system_database());
        assert!(!world.zero_volume_is_full);
        interpreter.resume(NONE, &mut world);
        let sounds = interpreter.take_sounds();
        assert_eq!(sounds.len(), 1);
        assert_eq!(
            (sounds[0].volume, sounds[0].pitch),
            (1.0, 1.0),
            "{:?}",
            sounds[0]
        );
        assert!(interpreter.take_unsupported().is_empty());
    }

    #[test]
    fn sound_files_with_lines_override_volume_and_pitch() {
        // Game.exe splits the file string, as the menu common
        // events' `\cself[9]` files from the system database are.
        let se = |file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, &[0x0200_0020, 0, 0, 0, 90, 110])
        };
        let (mut interpreter, mut world) = run(&[
            se("SystemFile/SE_MenuOpen.ogg"),
            se("SystemFile/SE_MenuOpen.ogg\r\n80\r\n108"),
            se("SystemFile/SE_MenuOpen.ogg\r\n0"),
        ]);
        interpreter.resume(NONE, &mut world);
        let file = "SystemFile/SE_MenuOpen.ogg";
        assert_eq!(
            interpreter.take_sounds(),
            [
                SoundEffect::from_percents(file.into(), 90, 110, 0.0),
                SoundEffect::from_percents(file.into(), 80, 108, 0.0),
                // Line 1 alone: volume 0 as written (no 0 → 100 rule),
                // the command's pitch.
                SoundEffect::from_percents(file.into(), 0, 110, 0.0),
            ]
        );
        assert!(interpreter.take_unsupported().is_empty());
        // A refused string registers as -1: row -1 stops (SE channel
        // `int_args[6]`, music over the fade `int_args[1]`).
        let refused = |header: i32, file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, &[header, 4, 0, 0, 100, 100, 2])
        };
        let (mut interpreter, mut world) =
            run(&[refused(0x0200_0020, "x\r\n80"), refused(0x0200_0000, "")]);
        interpreter.resume(NONE, &mut world);
        assert!(interpreter.take_sounds().is_empty());
        assert!(interpreter.take_unsupported().is_empty());
        assert_eq!(
            world.audio_requests,
            [
                AudioRequest::StopSounds {
                    channel: 2,
                    delay: 4
                },
                AudioRequest::Bgm(BgmChange::Stop { fade: 4 }),
            ]
        );
        // Music too: the loop start line is kept for the player, and
        // `int_args[6]` is the loop start when the string has no such line.
        let bgm = EventCommand {
            str_args: vec![WolfString::new("BGM/a.mid\r\n60\r\n120\r\n3")],
            ..command(140, &[0x0200_0000, 0, 0, 0, 100, 100, 0])
        };
        let plain = EventCommand {
            str_args: vec![WolfString::new("BGM/b.ogg")],
            ..command(140, &[0x0200_0000, 0, 0, 0, 100, 100, 2500])
        };
        let (mut interpreter, mut world) = run(&[bgm, plain]);
        interpreter.resume(NONE, &mut world);
        let play = |file: &str, volume, pitch, loop_start| {
            AudioRequest::Bgm(BgmChange::Play {
                file: file.into(),
                volume,
                pitch,
                fade: 0,
                start: 0,
                loop_start,
                pan: 0,
            })
        };
        assert_eq!(
            world.audio_requests,
            [
                play("BGM/a.mid", 60, 120, 3),
                play("BGM/b.ogg", 100, 100, 2500)
            ]
        );
    }

    #[test]
    fn a_loaded_save_resumes_its_music_at_the_levels_it_held() {
        let databases = Databases::new(None, None, None);
        let mut data = SaveData {
            bgm_file: "BGM/Town.mid".into(),
            ..SaveData::default()
        };
        let play = |volume, pitch, pan| BgmChange::Play {
            file: "BGM/Town.mid".into(),
            volume,
            pitch,
            fade: 0,
            start: 0,
            loop_start: 0,
            pan,
        };
        // An engine save holds no levels: the file plays at 100 %.
        assert_eq!(load_music(&data, &databases), play(100, 100, 0));
        // A Game.exe save holds the volume, the pitch and the pan.
        data.bgm_levels = Some(crate::save::BgmLevels {
            volume: 80,
            pitch: 120,
            pan: -30,
        });
        assert_eq!(load_music(&data, &databases), play(80, 120, -30));
        // A pitch of 0, as the Sample and v3 saves hold, plays at 100 %.
        data.bgm_levels = Some(crate::save::BgmLevels {
            volume: 100,
            pitch: 0,
            pan: 0,
        });
        assert_eq!(load_music(&data, &databases), play(100, 100, 0));
        data.bgm_file.clear();
        assert_eq!(load_music(&data, &databases), BgmChange::Stop { fade: 0 });
    }

    #[test]
    fn a_load_without_saved_pictures_clears_the_shown_ones() {
        let mut pictures = Pictures::new();
        pictures.replace([crate::picture::RestoredPicture {
            id: 3,
            source: PictureSource::File("Picture/title.png".into()),
            pattern: 0,
            look: crate::picture::PictureLook::default(),
            z_order: 0,
            show_order: 0,
        }]);
        assert!(!pictures.is_empty());
        // A save whose tail does not decode holds no picture table; the
        // title's pictures must not outlive the load.
        let data = SaveData {
            pictures: None,
            ..SaveData::default()
        };
        restore_save(
            data,
            0,
            &mut VariableStore::new(),
            &mut CommonSelves::default(),
            &mut Party::default(),
            &mut Databases::new(None, None, None),
            &mut pictures,
            &mut ScreenTone::default(),
        );
        assert!(pictures.is_empty());
    }

    #[test]
    fn a_load_restores_the_saved_screen_tone_and_keeps_the_shown_one_without() {
        let mut tone = ScreenTone::default();
        tone.change([50, 50, 80], 0);
        tone.tick();
        tone.tick();
        let mut shown = ScreenTone::default();
        let restore = |data: SaveData, shown: &mut ScreenTone| {
            restore_save(
                data,
                0,
                &mut VariableStore::new(),
                &mut CommonSelves::default(),
                &mut Party::default(),
                &mut Databases::new(None, None, None),
                &mut Pictures::new(),
                shown,
            );
        };
        let saved = SaveData {
            screen_tone: Some(tone),
            ..SaveData::default()
        };
        restore(saved, &mut shown);
        assert_eq!(shown.offsets(), [-127, -127, -51]);
        restore(SaveData::default(), &mut shown);
        assert_eq!(shown, tone);
    }

    /// `S[5] = name`, as CE 131 keeps the file name in `C[5]`.
    fn save_name(name: &str) -> EventCommand {
        EventCommand {
            str_args: vec![WolfString::new(name)],
            ..command(122, &[3_000_005, 0])
        }
    }

    #[test]
    fn saves_written_read_back_and_loaded() {
        // CE 131 "Execute Save Menu": 220 [0, C5] saves, 222 [C12, C5, V0]
        // writes into it, 221 reads it back, 220 [1, C5] loads it.
        let memory = crate::save::MemorySaves::new();
        let mut world = EventWorld {
            saves: Saves::new(Rc::new(memory.clone())),
            ..EventWorld::default()
        };
        world.databases.system = Some(crate::test_support::test_system_database());
        world.map_info.map_id = 2;
        world.map_info.hero.position = crate::contact::HalfPoint::of_tile(3, 4);
        world.map_info.hero.direction = 6;
        world.party.insert(1, "CharaChip/hero.png");
        world.set_playing_bgm(Some(1), "BGM/Battle.ogg");
        world.variables.set_int(SCOPE, 2_000_001, 7);
        world.variables.set_int(SCOPE, 2_000_009, 42);
        world.variables.set_string(3_000_002, "inn");
        let commands = [
            save_name("Save/Slot.sav"),
            command(220, &[0, 3_000_005]),
            command(222, &[2_000_009, 3_000_005, 2_000_000, 0]),
            command(221, &[2_000_010, 3_000_005, 2_000_000, 0]),
            command(221, &[3_000_003, 3_000_005, 3_000_002, 0]),
            // Slot 3 has no save: 222 creates it, and 221 reads the value back.
            command(222, &[2_000_009, 3, 2_000_000, 0]),
            command(221, &[2_000_011, 3, 2_000_000, 0]),
            // Self variables are never written.
            command(222, &[2_000_009, 3_000_005, 1_100_000, 0]),
        ];
        let mut world = run_to_end(&commands, world);
        assert_eq!(v(&world, 10), 42, "222 wrote V[0], 221 read it");
        assert_eq!(world.variables.string(3), "inn");
        assert_eq!(v(&world, 11), 42, "the created slot 3 holds what 222 wrote");
        assert!(memory.file("Save/SaveData03.sav").is_some(), "created");
        let saved = SaveData::from_bytes(
            &memory.file("Save/Slot.sav").unwrap(),
            WolfEncoding::ShiftJis,
        )
        .unwrap();
        assert_eq!(
            (
                saved.map_id,
                saved.position,
                saved.direction,
                saved.bgm_number
            ),
            (2, (3, 4), 6, Some(1))
        );
        assert_eq!(saved.variables.self_vars.len(), 0);
        // Change the world, then load: the saved state comes back, the
        // event ends, the screen freezes and fades, the music returns.
        world.variables.set_int(SCOPE, 2_000_001, 0);
        world.party.erase_all();
        world.audio_requests.clear();
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[
                save_name("Save/Slot.sav"),
                command(220, &[1, 3_000_005]),
                add(1, 100),
            ],
        );
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::GameLoaded {
                map_id: 2,
                x: 3,
                y: 4,
                direction: 6,
                events: Vec::new(),
                tiles: None,
                hero_opacity: None,
            })
        );
        assert!(!interpreter.is_running());
        assert_eq!((v(&world, 1), v(&world, 0)), (7, 42));
        assert_eq!(world.party.leader(), "CharaChip/hero.png");
        assert!(world.screen_transition.is_running());
        assert_eq!(world.playing_bgm, Some(1));
        assert_eq!(
            world.audio_requests,
            [AudioRequest::Bgm(BgmChange::Play {
                file: "BGM/Battle.ogg".into(),
                volume: 110,
                pitch: 90,
                fade: 0,
                start: 0,
                loop_start: 0,
                pan: 0,
            })]
        );
        // A missing save loads nothing; the event goes on in the same turn.
        let (mut interpreter, mut world) = run(&[command(220, &[1, 5]), add(1, 1)]);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(v(&world, 1), 1);
    }

    #[test]
    fn a_load_keeps_the_system_variables_the_save_does_not_hold() {
        // The v2.x Wolf game game over: CE 37 set variable 8 (Base Font Size) at start-up and the
        // `0x7D` layout's system record gives no variable back, so CONTINUE's load must not
        // zero it (message and choice windows then draw at size 0).
        let mut data = SaveData::default();
        data.variables.system.insert(0, 5);
        data.variables.system.insert(84, 9);
        let mut vars = VariableStore::default();
        for (n, value) in [(0, 1), (8, 20), (23, 6), (84, 2), (125, 4)] {
            vars.system.insert(n, value);
        }
        restore_save(
            data,
            3,
            &mut vars,
            &mut CommonSelves::default(),
            &mut Party::default(),
            &mut Databases::default(),
            &mut Pictures::default(),
            &mut ScreenTone::default(),
        );
        let system = |n: u32| vars.system.get(&n).copied();
        assert_eq!(system(0), Some(5), "the save's own value wins");
        assert_eq!(system(8), Some(20), "base font size stays");
        assert_eq!(system(23), Some(6), "ruby font size stays");
        assert_eq!(system(125), Some(4), "font thickness stays");
        assert_eq!(system(84), Some(2), "a read-only variable is the host's");
        assert_eq!(system(SYSTEM_SAVE_READ_CHECK), Some(1), "marked as loaded");
        assert_eq!(system(SYSTEM_CURRENT_SAVE), Some(3), "the slot loaded");
    }

    #[test]
    fn save_data_read_check_tells_a_save_from_none() {
        // CE 94 lines 259..263: `221 [C59, C8, 9000024]`, then "No
        // Data" when `C[59]` is 0.
        let memory = crate::save::MemorySaves::new();
        let world = EventWorld {
            saves: Saves::new(Rc::new(memory.clone())),
            ..EventWorld::default()
        };
        let world = run_to_end(
            &[
                command(220, &[0, 1]),
                command(221, &[2_000_020, 1, 9_000_024, 0]),
                command(221, &[2_000_021, 2, 9_000_024, 0]),
            ],
            world,
        );
        assert_eq!(v(&world, 20), 1, "slot 1 was saved");
        assert_eq!(v(&world, 21), 0, "slot 2 has no save");
        // Reading leaves the running game's own variable 24 alone.
        assert_eq!(world.variables.get_int(SCOPE, 9_000_024), 0);
        assert!(memory.file("Save/SaveData01.sav").is_some());
        // A loaded game reads 1, even from a save that never stored it.
        let mut stale = SaveData::default();
        stale.variables.globals.insert(0, 5);
        crate::save::SaveFiles::write(&memory, "Save/SaveData02.sav", &stale.to_bytes());
        let (mut interpreter, mut world) = run(&[command(220, &[1, 2])]);
        world.saves = Saves::new(Rc::new(memory));
        interpreter.resume(NONE, &mut world);
        assert_eq!(v(&world, 0), 5, "loaded");
        assert_eq!(world.variables.get_int(SCOPE, 9_000_024), 1);
    }

    #[test]
    fn parallel_events_cannot_load() {
        let memory = crate::save::MemorySaves::new();
        crate::save::SaveFiles::write(
            &memory,
            "Save/SaveData01.sav",
            &SaveData::default().to_bytes(),
        );
        let mut world = EventWorld {
            saves: Saves::new(Rc::new(memory)),
            ..EventWorld::default()
        };
        let mut interpreter = EventInterpreter::parallel();
        interpreter.start(SCOPE, &[command(220, &[1, 1]), add(1, 1)]);
        // The handler still returns 1: the event goes on.
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(interpreter.take_unsupported().len(), 1, "an error window");
        // Replay (mode 2) is not modelled.
        let (mut interpreter, mut world) = run(&[command(220, &[2, 1])]);
        interpreter.resume(NONE, &mut world);
        assert_eq!(interpreter.take_unsupported().len(), 1);
    }

    /// System variables 95 / 96 ("Playing BGM Volume / Tempo/Pitch (%)").
    fn bgm_levels(world: &EventWorld) -> (i32, i32) {
        (
            world.variables.get_int(SCOPE, 9_000_095),
            world.variables.get_int(SCOPE, 9_000_096),
        )
    }

    #[test]
    fn bgm_commands_set_the_playing_volume_and_pitch() {
        // 140 records the music it starts in system variables 95
        // and 96.
        let bgm = |int_args: &[i32], file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, int_args)
        };
        let mut world = EventWorld::default();
        world.databases.system = Some(crate::test_support::test_system_database());
        assert_eq!(bgm_levels(&world), (100, 100), "before any music");
        // List row 1 "BGM/Battle.ogg" (110 %, 90 %).
        let mut world = run_to_end(&[bgm(&[0x100, 0, 0, 0], "")], world);
        assert_eq!(bgm_levels(&world), (110, 90));
        // The row playing again changes neither.
        world.variables.set_int(SCOPE, 9_000_095, 50);
        let world = run_to_end(&[bgm(&[0x100, 0, 0, 0], "")], world);
        assert_eq!(bgm_levels(&world), (50, 90));
        // A file at 80 % volume, 120 % pitch.
        let file = |volume, pitch| bgm(&[0x0200_0000, 0, 0, 0, volume, pitch, 0], "BGM/x.ogg");
        let world = run_to_end(&[file(80, 120)], world);
        assert_eq!(bgm_levels(&world), (80, 120));
        // The same file is changed in place: the levels as given, a
        // volume of 0 too (the pitch of 0 reads 100 before).
        let world = run_to_end(&[file(0, 0)], world);
        assert_eq!(bgm_levels(&world), (0, 100));
        // A stop changes neither.
        let world = run_to_end(&[bgm(&[0x00FF_FF00, 0, 0, 0], "")], world);
        assert_eq!(bgm_levels(&world), (0, 100));
        // New music at volume 0 reads 100 (settings byte 39 or not).
        let world = run_to_end(
            &[bgm(&[0x0200_0000, 0, 0, 0, 0, 70, 0], "BGM/y.ogg")],
            world,
        );
        assert_eq!(bgm_levels(&world), (100, 70));
        // Events may write both (setter cases 95 and 96).
        let mut world = world;
        assert!(world.variables.set_int(SCOPE, 9_000_096, 150));
        assert_eq!(bgm_levels(&world), (100, 150));
    }

    #[test]
    fn map_music_sets_the_playing_volume_and_pitch() {
        // Game.exe's map load: the music as 140 starts it,
        // then 95 once more to the map's volume.
        let mut world = EventWorld::default();
        world.databases.system = Some(crate::test_support::test_system_database());
        // Map 1: BGM list row 1 (110 %, 90 %).
        let battle = world.start_map_bgm(1).unwrap();
        assert_eq!(
            (battle.file.as_str(), battle.volume),
            ("BGM/Battle.ogg", crate::audio::volume_gain(110, 4.0))
        );
        assert_eq!(bgm_levels(&world), (110, 90));
        assert_eq!(world.playing_bgm, Some(1));
        assert_eq!(world.variables.system_string(33), "BGM/Battle.ogg");
        // Back on a map with the row playing: 95 is the row's volume again,
        // 96 stays.
        world.variables.set_int(SCOPE, 9_000_095, 40);
        world.variables.set_int(SCOPE, 9_000_096, 70);
        assert!(world.start_map_bgm(1).is_some());
        assert_eq!(bgm_levels(&world), (110, 70));
        // Map 0: a file by name, "BGM/Field01_Juno.mid" at 100 % / 100 %.
        assert!(world.start_map_bgm(0).is_some());
        assert_eq!(bgm_levels(&world), (100, 100));
        assert_eq!(world.playing_bgm, None);
        // Map 2 names no music (-1): nothing changes.
        world.variables.set_int(SCOPE, 9_000_095, 30);
        assert_eq!(world.start_map_bgm(2), None);
        assert_eq!(bgm_levels(&world), (30, 100));
        assert_eq!(world.variables.system_string(33), "BGM/Field01_Juno.mid");
    }

    #[test]
    fn battle_end_restores_the_music_at_its_volume() {
        // CE 188 "X◆Battle Process": lines 12 / 13 keep system variables 95
        // / 96 in C99 / C98 and line 11 the file (system string 33) in C9;
        // line 238 plays the file back with them. Reading 0 there muted the
        // music after every battle.
        let restore = EventCommand {
            str_args: vec![WolfString::new("\\cself[9]")],
            ..command(140, &[0x0200_0000, 0, 0, 0, 1_600_099, 1_600_098, 0])
        };
        let battle = test_common_event(
            188,
            "X◆Battle Process",
            0,
            0,
            None,
            vec![
                command(124, &[1_600_025, 0x3000, 1]),
                command(122, &[1_600_009, 1, 9_900_033]),
                command(121, &[1_600_099, 9_000_095, 0, 0]),
                command(121, &[1_600_098, 9_000_096, 0, 0]),
                // The battle's music: list row 0, "BGM/Town.ogg" (80 %).
                command(140, &[0x0100_0000, 0, 0, 0]),
                restore,
            ],
        );
        for (map_id, file, volume, pitch) in [
            (0, "BGM/Field01_Juno.mid", 100, 100),
            (1, "BGM/Battle.ogg", 110, 90),
        ] {
            let events = CommonEvents::new(std::slice::from_ref(&battle));
            let mut world = EventWorld {
                common_events: events.clone(),
                ..EventWorld::default()
            };
            world.databases.system = Some(crate::test_support::test_system_database());
            world.start_map_bgm(map_id).unwrap();
            let mut interpreter = EventInterpreter::new();
            interpreter.start_common(SCOPE, events.get(188).unwrap());
            assert_eq!(
                interpreter.resume(NONE, &mut world),
                Some(InterpreterSignal::Completed)
            );
            let music: Vec<_> = world
                .audio_requests
                .iter()
                .filter_map(|request| match request {
                    AudioRequest::Bgm(BgmChange::Play {
                        file,
                        volume,
                        pitch,
                        ..
                    }) => Some((file.as_str(), *volume, *pitch)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                music,
                [("BGM/Town.ogg", 80, 100), (file, volume, pitch)],
                "map {map_id}"
            );
            assert_eq!(bgm_levels(&world), (volume, pitch));
            assert!(interpreter.take_unsupported().is_empty());
        }
    }

    #[test]
    fn picture_z_order_is_set_by_effect_28_and_read_by_field_23() {
        // SampleMapA event 20: `[448, 0, 10, 10, 1, 0, 0]` lifts picture 10
        // over 11 and 12.
        let mut world = EventWorld::default();
        let show = |id| picture(&[0x20, id, 0, 0, 0, 1, 255, 40, 30], "x");
        let commands = [
            show(10),
            show(11),
            show(12),
            command(290, &[448, 0, 10, 10, 1, 0, 0]),
            // A range, from variables: pictures 11..12 to -2.
            command(121, &[2_000_001, 11, 0, 0]),
            command(121, &[2_000_002, -2, 0, 0]),
            command(290, &[448, 0, 2_000_001, 12, 2_000_002, 0, 0]),
            command(124, &[2_000_010, 0x4000, 10, 23]),
            command(124, &[2_000_011, 0x4000, 11, 23]),
            // No picture 13: -1.
            command(124, &[2_000_013, 0x4000, 13, 23]),
            // Field 22 is a video's length, which reads 0 (21 its position).
            command(124, &[2_000_014, 0x4000, 10, 22]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        let z = |id| world.pictures.get(id).map(|p| p.z_order);
        assert_eq!((z(10), z(11), z(12)), (Some(1), Some(-2), Some(-2)));
        assert_eq!((v(&world, 10), v(&world, 11), v(&world, 13)), (1, -2, -1));
        assert_eq!(v(&world, 14), 0);
        assert!(interpreter.take_unsupported().is_empty());
    }

    // ---- the v2 game (WOLF v2.0x) commands --------------------------

    #[test]
    fn calls_by_name_expand_the_name_and_skip_missing_events() {
        // CE 4 "Room2" sets V[5]. `300 "Room\v[1]"` reaches it through V[1] = 2;
        // `300 "Gone"` names no event: Game.exe goes on without an error,
        // where a missing 210 target is skipped.
        let events = vec![test_common_event(
            4,
            "Room2",
            0,
            0,
            None,
            vec![command(121, &[2_000_005, 1, 0, 0])],
        )];
        let by_name = |name: &str| EventCommand {
            str_args: vec![WolfString::new(name)],
            ..command(300, &[0, 0])
        };
        let mut world = world_with(events);
        world.variables.set_int(SCOPE, 2_000_001, 2);
        let commands = [by_name("Room\\v[1]"), by_name("Gone"), by_name("Room9")];
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(v(&world, 5), 1);
    }

    #[test]
    fn force_close_message_ends_the_open_message() {
        let (mut interpreter, mut world) =
            run(&[message("Hello"), command(OPCODE_FORCE_CLOSE_MESSAGE, &[0])]);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("Hello"));
        world
            .variables
            .system
            .insert(crate::system_info::SYSTEM_MESSAGE_SHOWING, 1);
        // A parallel event's 105 reaches this interpreter through the world.
        let mut other = EventInterpreter::parallel();
        other.start(SCOPE, &[command(OPCODE_FORCE_CLOSE_MESSAGE, &[0])]);
        assert_eq!(
            other.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert!(std::mem::take(&mut world.close_message_request));
        assert_eq!(world.variables.system_var(12), 0);
        assert!(interpreter.force_close_message());
        assert_eq!(interpreter.message(), None);
        // The event goes on without a confirm.
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert!(!interpreter.force_close_message(), "no message to close");
    }

    #[test]
    fn return_to_title_ends_the_event_and_signals_the_host() {
        let commands = [
            message("Game over"),
            command(OPCODE_RETURN_TO_TITLE, &[0]),
            command(121, &[2_000_000, 1, 0, 0]),
        ];
        let (mut interpreter, mut world) = run(&commands[1..]);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::ReturnToTitle)
        );
        assert!(!interpreter.is_running());
        assert_eq!(v(&world, 0), 0, "the list is cleared");
        assert!(interpreter.take_unsupported().is_empty());
    }

    #[test]
    fn non_picture_updates_and_command_240_run_on() {
        // 177 / 178 set Game.exe's flag and return 1; 240 is the
        // dispatcher's default continuation.
        let commands = [
            command(OPCODE_STOP_NON_PIC, &[0]),
            command(OPCODE_RESUME_NON_PIC, &[0]),
            command(OPCODE_DEPRECATED_240, &[0]),
            command(121, &[2_000_000, 1, 0, 0]),
        ];
        let mut world = EventWorld::default();
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(v(&world, 0), 1);
    }

    #[test]
    fn party_push_to_front_packs_the_members() {
        let world = EventWorld {
            party: Party::from_sprites(["", "A.png", "", "B.png", "", "C.png"].map(str::to_owned)),
            ..EventWorld::default()
        };
        let world = run_to_end(&[command(270, &[4])], world);
        let slots: Vec<&str> = (0..6).map(|i| world.party.sprite(i)).collect();
        assert_eq!(slots, ["A.png", "B.png", "C.png", "", "", ""]);
    }

    #[test]
    fn scroll_screen_adds_tiles_or_pixels() {
        // The v2 game `[384, 0, -2]`: speed 8 (instant), "(Wait)", 2 tiles up.
        let mut world = EventWorld::default();
        world.variables.system.insert(118, 32);
        let world = run_to_end(
            &[
                command(OPCODE_SCROLL_SCREEN, &[0x180, 1, -2]),
                // Pixels (header bit 9), instant.
                command(OPCODE_SCROLL_SCREEN, &[0x280, 5, -3]),
            ],
            world,
        );
        assert_eq!(world.screen_scroll.offset(), (37, -67));
        assert!(!world.screen_scroll.is_moving());
    }

    #[test]
    fn scroll_screen_with_wait_holds_the_event_until_it_stops() {
        // Speed 1 is a pixel a frame; 3 pixels take 3 frames.
        let commands = [
            command(OPCODE_SCROLL_SCREEN, &[0x310, 0, 3]),
            command(121, &[2_000_000, 1, 0, 0]),
        ];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert!(world.screen_scroll.is_moving());
        for _ in 0..2 {
            world.screen_scroll.tick();
            assert_eq!(interpreter.resume(NONE, &mut world), None, "still moving");
        }
        assert_eq!(v(&world, 0), 0);
        world.screen_scroll.tick();
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!((v(&world, 0), world.screen_scroll.offset()), (1, (0, 3)));

        // Without the wait flag the event runs on while the screen moves.
        let commands = [
            command(OPCODE_SCROLL_SCREEN, &[0x210, 0, 3]),
            command(121, &[2_000_000, 1, 0, 0]),
        ];
        let world = run_to_end(&commands, EventWorld::default());
        assert_eq!(v(&world, 0), 1);
        assert!(world.screen_scroll.is_moving());
    }

    #[test]
    fn scroll_screen_locks_unlocks_and_returns_to_the_hero() {
        let mut world = EventWorld::default();
        let commands = [
            command(OPCODE_SCROLL_SCREEN, &[0x282, 0, 0]),
            command(OPCODE_SCROLL_SCREEN, &[0x280, 0, 8]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(NONE, &mut world);
        assert!(world.screen_scroll.is_locked());
        assert_eq!(world.screen_scroll.offset(), (0, 8));
        let unlock = [command(OPCODE_SCROLL_SCREEN, &[3, 0, 0])];
        let world = run_to_end(&unlock, world);
        assert!(!world.screen_scroll.is_locked());
        assert_eq!(
            world.screen_scroll.offset(),
            (0, 8),
            "unlock keeps the shift"
        );
        let back = [command(OPCODE_SCROLL_SCREEN, &[0x181, 0, -3])];
        let world = run_to_end(&back, world);
        assert_eq!(world.screen_scroll.offset(), (0, 0));
    }

    #[test]
    fn scroll_screen_skips_the_modes_it_does_not_know() {
        let mut world = EventWorld::default();
        let commands = [command(OPCODE_SCROLL_SCREEN, &[4, 0, 0])];
        assert_eq!(skipped_running(&mut world, &commands), [(281, 0)]);
    }

    #[test]
    fn overwrite_map_chips_queues_the_rectangle_for_the_host() {
        // The v2 game `[2, 14, 4, 1, 3, 0]` (erase) and `[2, 14, 4, 1, 1, 77]`:
        // the layer counts from 1, a literal chip converts.
        let overwrite = |layer, x, y, w, h, tile| ChipOverwrite {
            layer,
            x,
            y,
            width: w,
            height: h,
            tile,
        };
        let commands = [
            command(OPCODE_OVERWRITE_MAP_CHIPS, &[2, 14, 4, 1, 3, 0]),
            command(OPCODE_OVERWRITE_MAP_CHIPS, &[2, 14, 4, 1, 1, 77]),
            // The place and size by reference (V[1] = 5, V[2] = 2), and the
            // internal slot 17 from a variable (V[0]): base tile 1.
            command(
                OPCODE_OVERWRITE_MAP_CHIPS,
                &[3, 2_000_001, 0, 2_000_002, 1, 2_000_000],
            ),
            // Layers 0 and 4 do not exist; an empty rectangle fills nothing.
            command(OPCODE_OVERWRITE_MAP_CHIPS, &[0, 1, 1, 1, 1, 0]),
            command(OPCODE_OVERWRITE_MAP_CHIPS, &[4, 1, 1, 1, 1, 0]),
            command(OPCODE_OVERWRITE_MAP_CHIPS, &[1, 1, 1, 0, 1, 0]),
        ];
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_000, 17);
        world.variables.set_int(SCOPE, 2_000_001, 5);
        world.variables.set_int(SCOPE, 2_000_002, 2);
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(
            world.map_chip_overwrites,
            [
                overwrite(1, 14, 4, 1, 3, 104_444),
                overwrite(1, 14, 4, 1, 1, 69),
                overwrite(2, 5, 0, 2, 1, 1),
            ]
        );
    }

    #[test]
    fn loading_a_game_exe_save_signals_its_hero_and_map_events() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/goldens/Save/SaveData01.sav");
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        let memory = crate::save::MemorySaves::new();
        crate::save::SaveFiles::write(&memory, "Save/Slot.sav", &bytes);
        let world = EventWorld {
            saves: Saves::new(Rc::new(memory)),
            ..EventWorld::default()
        };
        let mut world = world;
        world.databases.system = Some(crate::test_support::test_system_database());
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
        );
        let Some(InterpreterSignal::GameLoaded {
            map_id,
            x,
            y,
            direction,
            events,
            hero_opacity,
            ..
        }) = interpreter.resume(NONE, &mut world)
        else {
            panic!("the Sample golden save did not load");
        };
        assert_eq!((map_id, x, y, direction), (1, 15, 23, 2));
        assert_eq!(events.len(), 24);
        assert_eq!(
            hero_opacity,
            Some(u8::MAX),
            "a Game.exe save holds her opaque"
        );
    }

    // ---- a native load replaces the changeable database and the pictures ----

    /// A game's CDB from `.targets/<game>/Data/BasicData`, if present.
    fn target_cdb(game: &str) -> Option<wolf_parsers::WolfDatabase> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets")
            .join(game)
            .join("Data/BasicData");
        let read = |name: &str| std::fs::read(dir.join(name)).ok();
        let (project, dat) = (read("CDataBase.project")?, read("CDataBase.dat")?);
        wolf_parsers::WolfDatabase::from_bytes(&project, &dat).ok()
    }

    /// The Game.exe save of `game` (`goldens/Save/SaveData01.sav`).
    fn target_save_bytes(game: &str) -> Option<Vec<u8>> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets")
                .join(game)
                .join("goldens/Save/SaveData01.sav"),
        )
        .ok()
    }

    /// `world`, with the Game.exe save `bytes` loaded by command 220.
    fn load_native(mut world: EventWorld, bytes: &[u8]) -> EventWorld {
        let memory = crate::save::MemorySaves::new();
        crate::save::SaveFiles::write(&memory, "Save/Slot.sav", bytes);
        world.saves = Saves::new(Rc::new(memory));
        world.databases.system = Some(crate::test_support::test_system_database());
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
        );
        let signal = interpreter.resume(NONE, &mut world);
        assert!(matches!(signal, Some(InterpreterSignal::GameLoaded { .. })));
        world
    }

    fn cdb_cell(world: &EventWorld, type_index: i32, row: i32, field: i32) -> Option<DbCell> {
        world.databases.get(
            DbKind::Variable,
            &DbAddress {
                type_name: None,
                type_index,
                data_name: None,
                data_index: row,
                field_name: None,
                field_index: field,
            },
        )
    }

    /// A world holding `cdb` and the title screen's pictures.
    fn world_before_load(cdb: wolf_parsers::WolfDatabase) -> EventWorld {
        let mut world = EventWorld {
            databases: Databases::new(None, Some(cdb), None),
            ..EventWorld::default()
        };
        for id in [19_999, 12_000] {
            world.pictures.apply(crate::picture::PictureCommand {
                ids: (id, id),
                delay: 0,
                action: crate::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/TitleGraphic.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
        }
        assert_eq!(world.pictures.len(), 2);
        world
    }

    #[test]
    fn a_loaded_sample_save_brings_its_cdb_and_clears_the_pictures() {
        let (Some(cdb), Some(bytes)) = (target_cdb("wolf_game"), target_save_bytes("wolf_game"))
        else {
            eprintln!("skipped: the Sample game or its golden save is absent");
            return;
        };
        // The game moved on since the save: another party, level and name.
        let mut played = cdb;
        played.types[6].data[0].int_values[1] = 3;
        played.types[0].data[12].int_values[0] = 9;
        played.types[0].data[12].string_values[0] = WolfString::new("Edy");
        let before = world_before_load(played);
        assert_eq!(cdb_cell(&before, 6, 0, 1), Some(DbCell::Int(3)));
        let world = load_native(before.clone(), &bytes);
        // Party slot 1 is actor 12, whose level is 5 and whose name is
        // "Wolfarl" (the preview of the save slot list).
        assert_eq!(cdb_cell(&world, 6, 0, 1), Some(DbCell::Int(12)));
        assert_eq!(cdb_cell(&world, 0, 12, 4), Some(DbCell::Int(5)));
        assert_eq!(
            cdb_cell(&world, 0, 12, 0),
            Some(DbCell::Str("Wolfarl".to_owned()))
        );
        // The save's row counts: 17 actors, 200 rows in the last type.
        let rows =
            |w: &EventWorld, t: usize| w.databases.variable.as_ref().unwrap().types[t].data.len();
        assert_eq!((rows(&world, 0), rows(&world, 19)), (17, 200));
        // Nothing else of the databases moved.
        assert_eq!(world.databases.user, before.databases.user);
        assert_eq!(
            world.databases.variable_rows,
            before.databases.variable_rows
        );
        // The title's pictures are gone; the Sample save holds none.
        assert!(world.pictures.is_empty());
    }

    #[test]
    fn a_loaded_save_whose_schema_differs_leaves_the_cdb_alone() {
        let (Some(cdb), Some(bytes)) = (target_cdb("wolf_game"), target_save_bytes("wolf_game"))
        else {
            eprintln!("skipped: the Sample game or its golden save is absent");
            return;
        };
        // Another type count.
        let mut fewer = cdb.clone();
        fewer.types.pop();
        let world = load_native(world_before_load(fewer.clone()), &bytes);
        assert_eq!(world.databases.variable, Some(fewer));
        // Another field count in one type.
        let mut narrower = cdb.clone();
        narrower.types[3].fields.pop();
        let world = load_native(world_before_load(narrower.clone()), &bytes);
        assert_eq!(world.databases.variable, Some(narrower));
        // The pictures are the save's all the same.
        assert!(world.pictures.is_empty());
    }

    #[test]
    fn a_loaded_save_adopts_its_own_row_counts() {
        let (Some(cdb), Some(bytes)) = (target_cdb("wolf_game"), target_save_bytes("wolf_game"))
        else {
            eprintln!("skipped: the Sample game or its golden save is absent");
            return;
        };
        let mut engine = cdb.clone();
        // Fewer rows than the save in type 0, more in type 19; the rows
        // that stay keep their names.
        engine.types[0].data.truncate(3);
        let extra = engine.types[19].data[0].clone();
        engine.types[19].data.extend(vec![extra; 5]);
        let name = engine.types[0].data[1].name.clone();
        let world = load_native(world_before_load(engine), &bytes);
        let types = &world.databases.variable.as_ref().unwrap().types;
        assert_eq!((types[0].data.len(), types[19].data.len()), (17, 200));
        assert_eq!(types[0].data[1].name, name);
        assert_eq!(cdb_cell(&world, 0, 16, 4), Some(DbCell::Int(1)));
    }

    #[test]
    fn a_loaded_v300_utf8_save_puts_its_black_picture_back() {
        let (Some(cdb), Some(bytes)) = (target_cdb("v300_utf8"), target_save_bytes("v300_utf8"))
        else {
            eprintln!("skipped: the UTF-8 3.x game or its golden save is absent");
            return;
        };
        let world = load_native(world_before_load(cdb), &bytes);
        let ids: Vec<_> = world.pictures.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [5000]);
        let black = world.pictures.get(5000).unwrap();
        assert_eq!(
            black.source,
            PictureSource::File("Picture/COM_Black.png".to_owned())
        );
        assert_eq!(black.pattern, 1);
        assert_eq!(
            (black.look.x, black.look.y, black.look.opacity),
            (0, 0, 255)
        );
        assert_eq!((black.look.zoom_width, black.look.zoom_height), (100, 100));
        assert_eq!((black.look.angle, black.z_order), (0, 0));
        assert!(!black.is_moving());
        assert_eq!(
            world.databases.variable.as_ref().map(|db| db.types.len()),
            Some(80)
        );
    }

    // ---- corpus bytecode compatibility (Pro and 3.3 games) ------------------

    /// Flags of a database command: kind in bits 8..12, the read mode in
    /// bit 12 and the type given by name in bit 16.
    fn db_flags(kind: i32, read: bool, by_name: bool) -> i32 {
        (kind << 8) | (i32::from(read) << 12) | (i32::from(by_name) << 16)
    }

    fn named_type(name: &str, int_args: &[i32]) -> EventCommand {
        EventCommand {
            str_args: ["", name, "", ""].map(WolfString::new).to_vec(),
            ..command(0, int_args)
        }
    }

    #[test]
    fn legacy_comments_and_pro_init_are_silent_no_ops() {
        let commands = [
            EventCommand {
                str_args: vec![WolfString::new("old note")],
                ..command(OPCODE_LEGACY_COMMENT, &[])
            },
            command(OPCODE_PRO_INIT, &[]),
            command(121, &[2_000_001, 7, 0, 0]),
        ];
        let mut world = EventWorld::default();
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(v(&world, 1), 7);
    }

    #[test]
    fn force_close_choice_is_dispatched_and_the_event_goes_on() {
        let commands = [
            command(OPCODE_FORCE_CLOSE_CHOICE, &[0]),
            command(121, &[2_000_001, 5, 0, 0]),
        ];
        let mut world = EventWorld::default();
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(v(&world, 1), 5);
    }

    #[test]
    fn case_402_ends_the_body_that_ran_like_a_case_marker() {
        let commands = [
            command(OPCODE_CASE_402, &[2]),
            at(1, command(121, &[2_000_001, 7, 0, 0])),
            command(OPCODE_BRANCH_END, &[]),
            command(121, &[2_000_002, 9, 0, 0]),
        ];
        let mut world = EventWorld::default();
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!((v(&world, 1), v(&world, 2)), (0, 9));
    }

    #[test]
    fn db_query_reads_a_cell_into_a_number_or_a_string() {
        // [field, row, type, flags, dest]: User database (kind 2) "Items".
        let flags = db_flags(2, true, true);
        let query = |args: &[i32]| EventCommand {
            command_type: OPCODE_DB_QUERY,
            ..named_type("Items", args)
        };
        let price = query(&[1, 1, 1, flags, 2_000_005]);
        let name = query(&[0, 0, 1, flags, 3_000_000]);
        let mut world = db_world();
        assert_eq!(skipped_running(&mut world, &[price, name]), []);
        assert_eq!(v(&world, 5), 8);
        assert_eq!(world.variables.string(0), "Stone");
    }

    #[test]
    fn db_query_with_an_unknown_kind_reads_the_user_database() {
        // A 3.3 game's CE 78: flags 70400 hold kind 3, which the spec reads
        // as the user database.
        let query = EventCommand {
            command_type: OPCODE_DB_QUERY,
            ..named_type("Items", &[1, 0, 1, 70_400, 2_000_005])
        };
        let mut world = db_world();
        assert_eq!(skipped_running(&mut world, &[query]), []);
        assert_eq!(v(&world, 5), 1);
    }

    #[test]
    fn db_query_of_a_missing_cell_leaves_the_destination() {
        let query = EventCommand {
            command_type: OPCODE_DB_QUERY,
            ..named_type("Nope", &[1, 0, 99, db_flags(2, true, true), 2_000_005])
        };
        let mut world = db_world();
        world.variables.set_int(SCOPE, 2_000_005, 42);
        assert_eq!(skipped_running(&mut world, &[query]), []);
        assert_eq!(v(&world, 5), 42);
    }

    fn rows_of(world: &EventWorld, name: &str) -> Vec<i32> {
        let db = world.databases.variable.as_ref().expect("cdb");
        let ty = db
            .types
            .iter()
            .find(|t| t.name.as_str() == name)
            .expect("type");
        ty.data.iter().map(|row| row.int_values[0]).collect()
    }

    fn dynamic_row(args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: OPCODE_DB_DYNAMIC_ROW,
            ..named_type("Owned Items", args)
        }
    }

    /// Command 252's flags: the action in bits 12..16 (0 insert, 1 delete,
    /// 2 copy, 3 sort), the type by name in bit 16.
    fn rows_flags(action: i32) -> i32 {
        db_flags(0, false, true) | (action << 12)
    }

    #[test]
    fn dynamic_rows_are_inserted_with_defaults_and_deleted() {
        // `[type, row, source, flags, count]`; the type is named.
        let mut world = db_world();
        // "Owned Items" holds rows [0, 3]: insert two blank rows at 1.
        let insert = dynamic_row(&[7, 1, 0, rows_flags(0), 2]);
        assert_eq!(skipped_running(&mut world, &[insert]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 0, 0, 3]);
        // Delete two rows from 0: the last two remain.
        let delete = dynamic_row(&[7, 0, 0, rows_flags(1), 2]);
        assert_eq!(skipped_running(&mut world, &[delete]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
        // A count past the end deletes what exists; a count of 0 acts once.
        let delete_all = dynamic_row(&[7, 1, 0, rows_flags(1), 100]);
        assert_eq!(skipped_running(&mut world, &[delete_all]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0]);
        let once = dynamic_row(&[7, 5, 0, rows_flags(0), 0]);
        assert_eq!(skipped_running(&mut world, &[once]), []);
        assert_eq!(
            rows_of(&world, "Owned Items"),
            [0, 0],
            "appended past the end"
        );
    }

    #[test]
    fn dynamic_rows_take_the_type_from_the_first_argument_not_the_action() {
        // `252 [1, 0, 0, 0, 1]` without a type name is type 1 (an action of
        // insert from the flags), where the first argument was once read as
        // the action.
        use crate::database::DbKind;
        let mut world = db_world();
        let before = world.databases.row_count(DbKind::Variable, 1).unwrap();
        let by_index = command(
            OPCODE_DB_DYNAMIC_ROW,
            &[1, 0, 0, rows_flags(0) & !(1 << 16), 1],
        );
        assert_eq!(skipped_running(&mut world, &[by_index]), []);
        assert_eq!(
            world.databases.row_count(DbKind::Variable, 1),
            Some(before + 1)
        );
    }

    #[test]
    fn dynamic_rows_copy_a_row_and_expand_the_type() {
        let mut world = db_world();
        // Copy row 1 (quantity 3) over row 0.
        let copy = dynamic_row(&[7, 0, 1, rows_flags(2), 1]);
        assert_eq!(skipped_running(&mut world, &[copy]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [3, 3]);
        // A destination past the last row grows the type.
        let grow = dynamic_row(&[7, 3, 1, rows_flags(2), 1]);
        assert_eq!(skipped_running(&mut world, &[grow]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [3, 3, 0, 3]);
    }

    #[test]
    fn copying_a_missing_source_row_is_not_a_skipped_command() {
        // A negative source names no row: nothing is copied, and the
        // command is not reported as skipped.
        let mut world = db_world();
        let copy = dynamic_row(&[7, 0, -1, rows_flags(2), 1]);
        assert_eq!(skipped_running(&mut world, &[copy]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
        // A negative target names none either.
        let copy = dynamic_row(&[7, -1, 1, rows_flags(2), 1]);
        assert_eq!(skipped_running(&mut world, &[copy]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    }

    /// Rows of "Items" as `(name, price)`.
    fn items_of(world: &EventWorld) -> Vec<(String, i32)> {
        let db = world.databases.variable.as_ref().expect("cdb");
        db.types[1]
            .data
            .iter()
            .map(|r| (r.string_values[0].as_str().to_owned(), r.int_values[0]))
            .collect()
    }

    fn sort_items(args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: OPCODE_DB_DYNAMIC_ROW,
            ..named_type("Items", args)
        }
    }

    fn pair(name: &str, price: i32) -> (String, i32) {
        (name.to_owned(), price)
    }

    #[test]
    fn dynamic_rows_sort_an_integer_column_in_both_orders() {
        // `[type, start, column, flags, count]`; the sort order is bits 20..24.
        let mut world = db_world();
        let descending = rows_flags(3) | (1 << 20);
        let sort = dynamic_row(&[7, 0, 0, descending, 2]);
        assert_eq!(skipped_running(&mut world, &[sort]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [3, 0]);
        let ascending = dynamic_row(&[7, 0, 0, rows_flags(3), 2]);
        assert_eq!(skipped_running(&mut world, &[ascending]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    }

    #[test]
    fn dynamic_rows_sort_a_string_column_by_the_column_argument() {
        let mut world = db_world();
        assert_eq!(items_of(&world), [pair("Stone", 1), pair("Herb", 8)]);
        // Column 0 is the item name: "Herb" sorts before "Stone".
        let by_name = sort_items(&[7, 0, 0, rows_flags(3), 2]);
        assert_eq!(skipped_running(&mut world, &[by_name]), []);
        assert_eq!(items_of(&world), [pair("Herb", 8), pair("Stone", 1)]);
        // Column 1 is the price: the whole rows move together.
        let by_price_up = sort_items(&[7, 0, 1, rows_flags(3), 2]);
        assert_eq!(skipped_running(&mut world, &[by_price_up]), []);
        assert_eq!(items_of(&world), [pair("Stone", 1), pair("Herb", 8)]);
        let by_price = sort_items(&[7, 0, 1, rows_flags(3) | (1 << 20), 2]);
        assert_eq!(skipped_running(&mut world, &[by_price]), []);
        assert_eq!(items_of(&world), [pair("Herb", 8), pair("Stone", 1)]);
    }

    #[test]
    fn dynamic_rows_sort_reads_start_column_and_count_through_variables() {
        let mut world = db_world();
        world.variables.set_int(SCOPE, 2_000_001, 0);
        world.variables.set_int(SCOPE, 2_000_002, 0);
        world.variables.set_int(SCOPE, 2_000_003, 2);
        let sort = dynamic_row(&[
            7,
            2_000_001,
            2_000_002,
            rows_flags(3) | (1 << 20),
            2_000_003,
        ]);
        assert_eq!(skipped_running(&mut world, &[sort]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [3, 0]);
    }

    #[test]
    fn dynamic_rows_sort_of_one_row_or_a_missing_column_changes_nothing() {
        let mut world = db_world();
        let one = dynamic_row(&[7, 0, 0, rows_flags(3) | (1 << 20), 1]);
        assert_eq!(skipped_running(&mut world, &[one]), []);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
        // A column the type lacks leaves the rows where they are.
        let bad_column = dynamic_row(&[7, 0, 9, rows_flags(3) | (1 << 20), 2]);
        let _ = skipped_running(&mut world, &[bad_column]);
        assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    }

    fn csv_world(files: &Rc<MemoryFiles>) -> EventWorld {
        let mut world = db_world();
        world.strings = StringServices::new(files.clone());
        world
    }

    fn file_io(path: &str) -> EventCommand {
        EventCommand {
            str_args: vec![WolfString::new(path)],
            ..command(
                OPCODE_DB_FILE_IO,
                &[1, 0, 0, db_flags(0, false, false), 2_000_006],
            )
        }
    }

    #[test]
    fn db_file_io_loads_csv_rows_into_the_type_and_reports_success() {
        // The shape of a Pro game's language file: a BOM and a
        // header line of field names, then quoted cells that hold line
        // breaks and doubled quotes.
        let csv =
            "\u{feff}Name,Price\r\n\"Axe\nthe \"\"big\"\" one\",10\r\nBow,20\r\nMap,notanumber\r\n";
        let files = Rc::new(MemoryFiles::default());
        files
            .0
            .borrow_mut()
            .insert("Data/Talk_2.csv".to_owned(), csv.as_bytes().to_vec());
        let mut world = csv_world(&files);
        world.variables.set_int(SCOPE, 2_000_003, 2);
        let load = file_io("Data/Talk_\\v[3].csv");
        assert_eq!(skipped_running(&mut world, &[load]), []);
        assert_eq!(v(&world, 6), 0);
        let items = &world.databases.variable.as_ref().expect("cdb").types[1];
        let cells: Vec<_> = items
            .data
            .iter()
            .map(|r| (r.string_values[0].as_str().to_owned(), r.int_values[0]))
            .collect();
        // The third row grew the type; its price did not parse and kept the
        // field's default (5).
        assert_eq!(
            cells,
            [
                ("Axe\nthe \"big\" one".into(), 10),
                ("Bow".into(), 20),
                ("Map".into(), 5)
            ]
        );
    }

    #[test]
    fn db_file_io_names_rows_from_the_dataname_cell() {
        // The export adds the flagged name at the end of each row; a comma in a name is
        // `<<COMMA>>`. A flagged cell in front of the fields moves none of them.
        let csv = "Name,Price,\r\n\
                   Axe,10,<<!--DATANAME--!>>Big<<COMMA>> Axe\r\n\
                   <<!--DATANAME--!>>Bow Row,Bow,20\r\n";
        let files = Rc::new(MemoryFiles::default());
        files
            .0
            .borrow_mut()
            .insert("Data/Names.csv".to_owned(), csv.as_bytes().to_vec());
        let mut world = csv_world(&files);
        assert_eq!(
            skipped_running(&mut world, &[file_io("Data/Names.csv")]),
            []
        );
        let items = &world.databases.variable.as_ref().expect("cdb").types[1];
        let rows: Vec<_> = items
            .data
            .iter()
            .map(|r| {
                (
                    r.name.as_str().to_owned(),
                    r.string_values[0].as_str().to_owned(),
                    r.int_values[0],
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("Big, Axe".into(), "Axe".into(), 10),
                ("Bow Row".into(), "Bow".into(), 20)
            ]
        );
    }

    #[test]
    fn spare_variable_text_codes_read_the_slot_of_their_digit() {
        // `\v1[3]` reads global 100_003 (spare variable 1, number 3), `\v[3]` global 3.
        let files = Rc::new(MemoryFiles::default());
        files.0.borrow_mut().insert(
            "Data/Talk_2.csv".to_owned(),
            b"Name,Price\r\nAxe,10\r\n".to_vec(),
        );
        let mut world = csv_world(&files);
        world.variables.set_int(SCOPE, 2_000_003, 1);
        world.variables.set_int(SCOPE, 2_100_003, 2);
        let loaded = |world: &mut EventWorld, path: &str| {
            skipped_running(world, &[file_io(path)]);
            v(world, 6)
        };
        assert_eq!(loaded(&mut world, "Data/Talk_\\v1[3].csv"), 0);
        assert_eq!(loaded(&mut world, "Data/Talk_\\v[3].csv"), -1);
        assert_eq!(loaded(&mut world, "Data/Talk_\\v0[3].csv"), -1);
        assert_eq!(loaded(&mut world, "Data/Talk_\\v2[3].csv"), -1);
    }

    #[test]
    fn db_file_io_of_a_missing_file_reports_minus_one_and_goes_on() {
        let files = Rc::new(MemoryFiles::default());
        let mut world = csv_world(&files);
        assert_eq!(skipped_running(&mut world, &[file_io("Data/none.csv")]), []);
        assert_eq!(v(&world, 6), -1);
        // No host at all behaves the same.
        let mut bare = db_world();
        assert_eq!(skipped_running(&mut bare, &[file_io("Data/none.csv")]), []);
        assert_eq!(v(&bare, 6), -1);
    }

    fn lottery(weight_field: i32) -> EventCommand {
        EventCommand {
            command_type: OPCODE_DB_LOTTERY,
            ..named_type(
                "Owned Items",
                &[2_000_007, weight_field, 0, db_flags(0, false, true), 1],
            )
        }
    }

    #[test]
    fn db_lottery_picks_a_row_by_weight() {
        // "Owned Items" weights are [0, 3]: only row 1 can win.
        for seed in 0..20 {
            let mut world = db_world();
            world.set_random(crate::random::SeededRandom::new(seed));
            assert_eq!(skipped_running(&mut world, &[lottery(0)]), []);
            assert_eq!(v(&world, 7), 1, "seed {seed}");
        }
    }

    #[test]
    fn db_lottery_without_weight_picks_nothing() {
        let mut world = db_world();
        // Field 9 does not exist: every weight reads 0.
        assert_eq!(skipped_running(&mut world, &[lottery(9)]), []);
        assert_eq!(v(&world, 7), -1);
    }

    /// [`info_map`] whose events 7 (the running one) and 12 have pages that
    /// run `commands`.
    fn callable_map(commands: &[Vec<EventCommand>; 2]) -> MapInfo {
        use crate::native_characters::{EventRecord, MapEventPages, PageRecord};
        let page = |commands: &Vec<EventCommand>| PageRecord {
            tile_id: -1,
            opacity: 255,
            render_mode: 0,
            direction: 2,
            frame: 1,
            settings: [3, 3, 3],
            move_type: 0,
            flags: 0,
            route_flags: 0,
            shadow_graphic: 0,
            route: Vec::new(),
            commands: std::sync::Arc::new(commands.clone()),
        };
        let record = |id, commands: &Vec<EventCommand>| EventRecord {
            id,
            name: String::new(),
            pages: vec![page(commands)],
        };
        MapInfo {
            pages: MapEventPages(std::sync::Arc::new(vec![
                record(7, &commands[0]),
                record(12, &commands[1]),
            ])),
            ..info_map()
        }
    }

    #[test]
    fn calling_a_map_event_runs_its_page_and_a_missing_one_is_a_no_op() {
        // 210 `[event, header, page]`: map event IDs are below 500,000, -1
        // is the running event.
        let called = [
            vec![command(121, &[2_000_002, 5, 0, 0])],
            vec![command(121, &[2_000_001, 77, 0, 0])],
        ];
        let call = |target: i32, page: i32| command(OPCODE_CALL, &[target, 0, page]);
        let after = command(121, &[2_000_000, 1, 0, 0]);
        let mut world = EventWorld {
            map_info: callable_map(&called),
            ..EventWorld::default()
        };
        let commands = [
            call(12, 0), // event 12's page 1
            call(-1, 0), // this event's page 1
            call(99, 0), // no such event: nothing happens
            call(12, 4), // no such page: nothing happens
            after,
        ];
        assert_eq!(skipped_running(&mut world, &commands), []);
        assert_eq!(
            [v(&world, 0), v(&world, 1), v(&world, 2)],
            [1, 77, 5],
            "both pages ran, and the event went on past the missing ones"
        );
    }

    #[test]
    fn network_commands_report_offline() {
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_004, 9);
        let network = command(OPCODE_NETWORK, &[0, 2_000_004, 0]);
        assert_eq!(skipped_running(&mut world, &[network]), []);
        assert_eq!(v(&world, 4), 0);
    }
}
