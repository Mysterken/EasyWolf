//! `EasyWolf` host core: the game runner every platform front end drives.
//!
//! [`EngineHost`] ticks the event VM, follows map transfers and loads the
//! images it needs, then composites each frame into a
//! [`wolf_render::FrameBuffer`]. It reads the game's `Data` folder through
//! [`GameFiles`], so the desktop serves it from disk and the browser from
//! memory; windows, audio devices and key events stay with each front end.
//!
//! Sits between `wolf-core` / `wolf-render` and the front ends (`wolf-desktop`, `wolf-web`,
//! `wolf-android`). It has no UI toolkit: the Slint settings modal, HUD and launcher of `wolf-ui`
//! are bridged onto its overlay layer by the `wolf-host-ui` crate.
//!
//! # Modules
//!
//! - Running a game: [`engine`] (tick and frame), [`timestep`], [`pacing`], [`assets`],
//!   [`files`] and [`fonts`].
//! - Finding and importing games: [`library`], [`containers`], [`import`], [`importer`],
//!   [`picker`], [`sideload`] and [`streaming`].
//! - Player state: [`settings`], [`preferences`], [`saves`], [`patches`] and [`refusal`].
//! - Distribution: [`pack_config`], the creator's `easywolf.toml` and the policy it puts on the
//!   settings.
//! - Overlays: [`overlay_layer`], the pixel layer the `wolf-host-ui` screens draw into.
//! - Input and presentation: [`mod@pointer`], [`text_entry`] and [`scaler`].
//! - Diagnostics: [`crash_report`], [`session_log`], [`log_filter`] and [`mem_budget`].
//!
//! The `mem_stats` (feature `mem-stats`), `native_audio` (feature `native-audio`) and
//! `winit_keys` (feature `winit-keys`) modules are compiled only with their features.

#![cfg_attr(not(any(test, feature = "test-support")), deny(missing_docs))]
// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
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
mod exe_version_tests;
#[cfg(test)]
#[path = "../../../test_support/fixtures.rs"]
mod fixtures;

#[cfg(any(test, feature = "test-support"))]
pub mod archive_fixtures;
#[cfg(any(feature = "archive-7z", feature = "archive-rar"))]
mod archive_window;
pub mod assets;
pub mod audio_length;
pub mod audio_volume;
pub mod block_ring;
pub mod calendar;
#[cfg(not(target_arch = "wasm32"))]
pub mod clock;
pub mod container_keys;
pub mod containers;
pub mod crash_report;
pub mod custom_controls;
pub mod engine;
#[cfg(not(target_arch = "wasm32"))]
pub mod file_source;
pub mod files;
pub mod fonts;
pub mod game_controls;
pub mod game_metadata;
pub mod game_source;
pub mod gamepad;
pub mod history;
mod image_pixels;
#[cfg(not(target_arch = "wasm32"))]
pub mod import;
#[cfg(not(target_arch = "wasm32"))]
pub mod importer;
#[cfg(not(target_arch = "wasm32"))]
pub mod library;
pub mod log_filter;
pub mod mem_budget;
#[cfg(feature = "mem-stats")]
pub mod mem_stats;
pub mod moments;
#[cfg(feature = "native-audio")]
pub mod native_audio;
pub mod opt_out;
pub mod overlay_layer;
#[cfg(not(target_arch = "wasm32"))]
pub mod own_saves;
pub mod pacing;
pub mod pack_config;
#[cfg(not(target_arch = "wasm32"))]
pub mod patches;
pub mod perf_hint;
pub mod phase_lock;
#[cfg(not(target_arch = "wasm32"))]
pub mod picker;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub mod pipeline_cache;
pub mod pointer;
pub mod precise_wait;
pub mod preferences;
pub mod probe;
mod probe_cursor;
pub mod process_memory;
#[cfg(feature = "archive-rar")]
pub mod rar_source;
pub mod refusal;
pub mod reopen;
#[cfg(not(target_arch = "wasm32"))]
pub mod save_history;
#[cfg(not(target_arch = "wasm32"))]
pub mod saves;
#[cfg(not(target_arch = "wasm32"))]
pub mod saves_jobs;
pub mod scaler;
pub mod session_log;
pub mod settings;
#[cfg(feature = "archive-7z")]
pub mod sevenz_source;
pub mod sideload;
pub mod speech;
pub mod streaming;
#[cfg(any(test, feature = "test-support"))]
pub mod stub_container;
pub mod system_language;
pub mod target;
pub mod text_entry;
mod texture_cache;
pub mod timestep;
mod touch_map;
pub mod ui_feedback;
pub mod update_check;
pub mod vorbis_comments;
pub mod vsync_steps;
mod warm_files;
#[cfg(feature = "winit-keys")]
pub mod winit_keys;
#[cfg(not(target_arch = "wasm32"))]
pub mod zip_files;
pub mod zip_source;
pub mod zip_writer;

pub use assets::{AssetLoader, LoadedGame, MapAssets, game_title, game_titles, has_game_dat};
pub use audio_volume::{SpeechGain, VolumeHandle, Volumes, scaled_speech};
#[cfg(not(target_arch = "wasm32"))]
pub use clock::InstantClock;
pub use container_keys::{
    ContainerContext, ContainerKeyResolver, ContainerKeys, ContainerOrigin, ContainerSiblings,
    GameExecutables,
};
pub use containers::{
    ArchiveNames, ContainerError, ContainerProvider, ContainerRegistry, RegistrySeed,
    WolfArchiveFiles,
};
pub use engine::{
    BUG_BUNDLE_SCHEMA_VERSION, BUNDLE_INPUT, BUNDLE_MANIFEST, BUNDLE_MOUSE, BUNDLE_PRE_STATE,
    BUNDLE_REPORT, BUNDLE_SCREENSHOT, BUNDLE_STATE, BundleExtract, BundleStart,
    COMPRESSED_STATE_MAGIC, DebugOptions, EngineHost, EnginePrep, INPUT_RING_CAPACITY, InputRing,
    MemoryPressureLevel, PRE_STATE_INTERVAL_TICKS, PendingTransfer, REPLAY_TICKS_PER_STEP,
    START_RECORDING_MAX_BYTES, START_RECORDING_MAX_TICKS, StartAction, StateRestoreError,
    StateRestoreReport, TRACE_RING_CAPACITY, TapInteraction, TestStart, TraceRingSink,
    TransferError, WarningSink, extract_start_from_bundle, extract_state_from_bundle,
    is_bug_bundle,
};
#[cfg(not(target_arch = "wasm32"))]
pub use file_source::FileSource;
pub use files::{
    ASSET_INDEX_FILE, BASIC_DATA, FallbackFiles, GameFiles, LayeredFiles, MemoryFiles,
    MemoryGameFolder, is_archive_name, is_forbidden_write_path, is_rooted_path, mount_archives,
    mount_archives_with, open_memory_files, open_memory_files_with, open_shared_memory_files_with,
    resolve_ignoring_case, safe_relative_path, use_basic_folder,
};
#[cfg(not(target_arch = "wasm32"))]
pub use files::{
    DirFiles, DiskGameFolder, list_save_folder, open_archive_files, open_archive_files_with,
    open_dir_files, open_dir_files_with,
};
pub use fonts::{
    FontAssignment, FontFace, FontLibrary, assign_fonts, game_font_library, primary_face,
};
pub use overlay_layer::{LayerRect, LayerSlide, LayerUpload, OverlayLayer, composite_onto};
pub use pack_config::{
    DesktopWindowConfig, PackConfig, PackPreset, PackWarning, SettingsPolicy, TargetPlatform,
    WindowScale,
};
#[cfg(not(target_arch = "wasm32"))]
pub use patches::{
    ImportedPatch, PatchEntry, PatchError, PatchList, PatchPlan, PatchStore, display_name_for,
    patch_plan,
};
pub use pointer::{
    DEFAULT_PIXELS_PER_MM, LONG_PRESS, MappedPoint, POINTER_LEFT, POINTER_MIDDLE, POINTER_RIGHT,
    Pointer, PointerInput, SWIPE_STEP_MM, Swipe, TAP_CLICK_FRAMES, TAP_SLOP, TAP_SLOP_MM,
    TOUCH_HOLD_DELAY, Tap, ViewRect,
};
pub use probe::{
    Changed, CursorKind, CursorReader, Explored, Explorer, Fields, NodeMap, ProbeBudget,
    ProbeCursor, ProbeFailure, ProbeLog, ProbeRecord, ProbeResult, Rect, Seat, StartFailure,
    probe_tap_path, waits_for_basic_keys,
};
pub use refusal::{
    Refusal, parse_game_passphrase, refusal_of, refusal_of_with, renamed_data_beside_gamepro,
    renamed_data_beside_gamepro_reading,
};
pub use settings::{
    ButtonLayout, CameraSmoothing, DpadStyle, FilterMode, HudCorner, HudMode, PadLayout,
    PlayerSettings, PortraitPosition, ScaleMode, Settings, SettingsNav, SoundFontChoice,
    TapDashMode, ThemeMode, UiSize, VsyncMode,
};
pub use speech::{NullSpeech, SpeechEngine};
pub use text_entry::{Composition, EntryKey, TextEntry};
pub use timestep::{FixedTimestep, MAX_CATCH_UP_TICKS};
pub use warm_files::{WARM_BYTES_MAX, WARM_FILE_MAX, WarmFiles};
pub use wolf_parsers::{ArchiveKeyConfig, KeyConfigError};

/// Indexes the host's fonts ([`FontLibrary::system`]) if that was not done yet. The index is
/// built once per process and takes seconds on a phone, so a front end calls this from a
/// background thread as soon as it opens, long before a game starts.
#[cfg(not(target_arch = "wasm32"))]
pub fn warm_system_fonts() {
    let _ = FontLibrary::system();
}
