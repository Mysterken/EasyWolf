//! `EasyWolf` core engine runtime: platform-agnostic game state and logic.
//!
//! # Pipeline position
//!
//! `wolf-core` sits between the binary readers and the front ends:
//! `wolf-parsers` decodes the game's data files into plain structures, this crate runs the
//! deterministic simulation on top of them, and `wolf-render` and `wolf-host` draw and drive
//! it for the desktop, web and Android front ends. The crate does no I/O, windowing or
//! drawing itself: audio, text measurement and file access reach it through traits
//! ([`AudioEngine`], [`picture::PictureMetrics`], [`string_command::StringHost`]).
//!
//! The simulation advances in fixed ticks of 60 updates per second. Variables are wrapping
//! 32-bit `i32` values, map positions are in tiles or half tiles (two per tile), and screen
//! positions are in pixels.
//!
//! # Subsystems
//!
//! - Event execution: [`interpreter`] (the command interpreter), [`event`] (map events and
//!   their triggers), [`common_event`] and [`parallel`] (common and parallel events),
//!   [`variables`] and [`database`] (variable references and the three databases).
//! - Characters and the map: [`player`], [`follower`], [`actor`] (routes and per-character
//!   state), [`character_shadow`], [`direction`], [`collision`], [`contact`], [`find_path`] and
//!   [`map_edit`].
//! - Presentation state: [`picture`] and [`picture_effect`], [`message`] and [`text_codes`],
//!   [`screen`], [`fog`], [`panorama`], [`transition`] and [`audio`].
//! - Input: [`input`], [`key_input`] and [`key_permissions`].
//! - Persistence: [`save`] and [`native_stream`] (the typed state stream of a native save),
//!   with [`native_characters`] and [`native_patch`] rebuilding and patching it.
//! - Environment queries: [`system_info`] and [`string_command`].

// The workspace level is `deny`. The library has no exception (the one `allow(unsafe_code)` of the
// crate is the allocator of the `steady_state_zero_alloc` integration test, a separate crate), and
// `forbid` keeps it that way.
#![forbid(unsafe_code)]
// Every public item is documented. The test fixtures and the `test-support` helpers are outside the
// guard, like the strict lints below.
#![cfg_attr(not(any(test, feature = "test-support")), deny(missing_docs))]
// The strict lints are cleared in the library code (`just lint-strict` reports 0): a new unwrap,
// unchecked index, plain arithmetic on data, `as` cast or very long function fails the normal clippy.
// A site that is sound by construction takes `#[allow(clippy::lint, reason = "...")]` on the smallest
// scope. Test code and the `test-support` fixtures are outside the guard.
#![cfg_attr(
    not(any(test, feature = "test-support")),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays,
        clippy::dbg_macro,
        clippy::todo,
        clippy::unimplemented,
        clippy::print_stdout,
        clippy::print_stderr
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[cfg(test)]
#[path = "../../../test_support/fixtures.rs"]
mod fixtures;

pub mod actor;
pub mod animation;
pub mod audio;
pub mod audio_loop;
mod camera_axes;
pub mod character_effect;
mod character_path;
pub mod character_shadow;
pub mod choice_hit;
pub mod clock_tape;
pub mod collision;
pub mod command_list;
pub mod common_event;
pub mod compat;
pub mod contact;
pub mod crash_context;
pub mod database;
mod database_index;
pub mod direction;
mod ecma_regex;
pub mod event;
pub mod find_path;
pub mod fog;
pub mod follower;
pub mod input;
pub mod interpreter;
pub mod key_input;
pub mod key_permissions;
pub mod map_edit;
pub mod map_info;
pub mod message;
pub mod motion_history;
pub mod native_characters;
mod native_fresh_templates;
pub mod native_patch;
mod native_picture_templates;
pub mod native_stream;
pub mod panorama;
pub mod parallel;
pub mod party;
pub mod picture;
pub mod picture_effect;
pub mod play_time;
pub mod player;
pub mod random;
pub mod save;
mod save_pictures;
pub mod savestate;
pub mod scene_manifest;
pub mod screen;
pub mod screen_mask;
pub mod screen_position;
pub mod speech;
pub mod string_command;
pub mod system_info;
pub mod text_codes;
pub mod tile_passability;
pub mod trace;
pub mod transition;
pub mod var_table;
pub mod variables;
pub mod xy_array;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use animation::event_sheet_column;
pub use audio::{
    AudioEngine, AudioMixer, AudioRequest, BgmChange, BgmTrack, MapBgs, NullAudio, RecordingAudio,
    SoundEffect, VideoAudio, VideoAudioClip, VideoAudioEvent, VideoAudioState, map_bgs,
};
pub use character_effect::{
    CharacterChange, CharacterChangeRequest, CharacterEffect, CharacterEffectRequest,
    CharacterEffects,
};
pub use character_shadow::{CharacterShadows, NO_SHADOW, effective_follower_shadow};
pub use choice_hit::{ChoiceHitForm, ChoiceHitLayout, ChoiceHitRow, ChoiceHitSettings};
pub use collision::{
    CollisionWorld, MapCollision, Mover, NoClip, Occupant, UnitOccupants, is_empty_tile,
    is_undrawn_tile,
};
pub use common_event::{CommonEventDef, CommonEvents, StartCondition, Trigger};
pub use compat::{ANSI_FACE_FALLBACK, CompatProfile, HostLocale};
pub use contact::{HalfPoint, StepUnit};
pub use database::{CdbMismatch, Databases, DbCell, DbKind, LoadedDatabase, NameRead, map_loop};
pub use direction::Direction;
pub use event::{EventRunner, TRIGGER_ACTION_KEY, TRIGGER_PLAYER_TOUCH};
pub use fog::{
    DEFAULT_FOG_BLEND, DEFAULT_FOG_NUMBER, DEFAULT_FOG_OPACITY, FOG_FROM_STRING, FOG_NONE,
    FOG_SCREEN_DARKENING, FogBlend, FogImageError, FogLayer, FogLoad, FogSpec, SYSTEM_FOG_BLEND,
    SYSTEM_FOG_NUMBER, SYSTEM_FOG_OPACITY, SYSTEM_FOG_SPEED_X, SYSTEM_FOG_SPEED_Y, fog_alpha,
    fog_row,
};
pub use follower::Follower;
pub use input::{InputSnapshot, KeyboardKeys, MouseState, dik_code, dik_name};
pub use interpreter::Said;
pub use interpreter::{
    AnomalyCounters, BehaviorAnomaly, ChoiceCancel, ChoiceColor, ChoiceImage, ChoicePrompt,
    ChoiceRows, ChoiceStyle, ControlInput, EventInterpreter, EventWorld, InterpreterSignal,
    UnsupportedCommand,
};
pub use key_input::{
    BasicKeyRead, BasicKeyReads, KeyDevice, KeyInput, KeyRequirements, MouseReadMode, QuickKey,
    scan_key_requirements,
};
pub use key_permissions::{KeyMask, KeyPermissions};
pub use map_info::{CharacterInfo, EventInfo, FollowerPlace, MapGrid, MapInfo};
pub use panorama::{
    MapPanoramaSpec, PANORAMA_FROM_FILENAME, PANORAMA_IMAGE_TYPE, PANORAMA_KEEP, PANORAMA_NONE,
    PanoramaPick, map_panorama, map_panorama_pick, panorama_by_number,
};
pub use parallel::{NO_MAP_EVENT, ParallelCommonEvents};
pub use picture::{
    Anchor, AttachLayer, AttachOp, Attachment, BlendMode, Picture, PictureAttach,
    PictureAttachments, PictureLook, PictureSource, PictureTraits, Pictures, RestoredPicture,
};
pub use play_time::{MonotonicClock, PlayTime};
pub use player::{DEFAULT_SPRINT_TICKS, DEFAULT_WALK_TICKS, Player};
pub use random::{
    RandomSource, SeededRandom, SharedRandom, TapeAlignment, TapeRandom, TapeRestore,
};
pub use save::{
    MapTiles, MapTileset, MemorySaves, NATIVE_MAGICS, NativeBase, NativePicture, NativeSave,
    NativeSkip, NativeTail, SaveData, SaveEntropy, SaveFileInfo, SaveFiles, SaveWrite, SavedBgs,
    SavedEvent, SavedRoute, Saves,
};
pub use scene_manifest::{
    SceneDependencies, extract_command_dependencies, extract_scene_dependencies,
};
pub use speech::{pick_voice, speech_rate, speech_volume, voice_language};
pub use string_command::{
    ImagePixel, SpeechRequest, StringHost, StringServices, TextInput, TextInputAnswer,
    TextInputRequest,
};
pub use system_info::{GAME_EXE_VERSION, SYSTEM_PANORAMA_NUMBER, SYSTEM_WINDOW_ACTIVE, SystemInfo};
pub use text_codes::{
    Align, DialogControl, ExpandedText, ImageCrop, InlineImage, LayoutCode, MAX_ICON_ID, TextLine,
    TextSpan, icon_file,
};
pub use tile_passability::TilePassability;
pub use trace::{
    CommandTrace, NoopTraceSink, ObjectTrace, TickTrace, TraceHandle, TraceIndex, TraceSink,
    TraceSpace, TraceValue, VarWriteTrace, WaitTrace,
};
pub use transition::{ScreenCapture, ScreenTransition, Transition, TransitionOverlay};
pub use variables::{
    CommonSelf, CommonSelves, EventScope, RESET_BY_F12, RESET_BY_TITLE_COMMAND,
    SYSTEM_RESET_HISTORY, SystemLanguage, VarRef, VariableStore,
};
