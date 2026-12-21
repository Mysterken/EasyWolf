//! Platform-independent game runner: simulation tick and frame rendering,
//! over a [`GameFiles`] `Data` folder.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use wolf_core::AnomalyCounters;
use wolf_core::actor::{EventActor, ROUTE_SKIP, RouteTarget, route};
use wolf_core::event::UNKNOWN_MAP_ID;
use wolf_core::follower::FOLLOWER_COUNT;
use wolf_core::interpreter::TRANSFER_TARGET_HERO;
use wolf_core::map_edit::TileGrid;
use wolf_core::picture::{Metrics, Picture, PictureMetrics, PictureSource};
use wolf_core::play_time::{MonotonicClock, PlayTime};
use wolf_core::screen_mask::MaskOp;
use wolf_core::system_info::{
    FontMode, SYSTEM_ALLOW_MOUSE_ON_WINDOWS, SYSTEM_BASE_FONT_SIZE, SYSTEM_CHOICE_MARGIN_X,
    SYSTEM_CHOICE_MARGIN_Y, SYSTEM_CHOICE_SEPARATION, SYSTEM_CHOICE_WINDOW_X,
    SYSTEM_CHOICE_WINDOW_Y, SYSTEM_CONTINUE_ICON_X, SYSTEM_CONTINUE_ICON_Y, SYSTEM_FONT_THICKNESS,
    SYSTEM_KEYBOARD_INPUT_X, SYSTEM_KEYBOARD_INPUT_Y, SYSTEM_LETTER_SPACING, SYSTEM_LINE_SPACING,
    SYSTEM_MAP_ZOOM_SMOOTH, SYSTEM_MESSAGE_WINDOW_X, SYSTEM_MESSAGE_WINDOW_Y,
    SYSTEM_SHOW_CHOICE_WINDOW, SYSTEM_TILE_SIZE,
};
use wolf_core::system_info::{
    SYSTEM_DATE_TIME, SYSTEM_STRING_TITLE_BAR, SYSTEM_TOUCH_TO_MOUSE, title_bar,
};
use wolf_core::{
    AudioEngine, AudioMixer, AudioRequest, BgmChange, CollisionWorld, Direction, EventRunner,
    ExpandedText, FOG_SCREEN_DARKENING, FogBlend, FogLayer, FogLoad, HalfPoint, ImageCrop,
    InlineImage, InputSnapshot, InterpreterSignal, MapCollision, MapPanoramaSpec, MouseState,
    NullAudio, Player, RESET_BY_F12, RESET_BY_TITLE_COMMAND, SYSTEM_FOG_BLEND, SYSTEM_FOG_OPACITY,
    SYSTEM_RESET_HISTORY, SYSTEM_WINDOW_ACTIVE, SaveFiles, Saves, ScreenCapture, StepUnit,
    StringHost, StringServices, SystemInfo, TRIGGER_ACTION_KEY, TextInputAnswer, TextSpan,
    UnsupportedCommand, fog_alpha,
};
use wolf_core::{ChoiceHitLayout, ChoiceHitSettings};
use wolf_core::{
    PANORAMA_FROM_FILENAME, PANORAMA_KEEP, PANORAMA_NONE, SYSTEM_PANORAMA_NUMBER,
    map_panorama_pick, panorama_by_number,
};
use wolf_parsers::{MovementRoute, RouteCommand, WolfMap, WolfTileSet};
use wolf_render::debug_overlay;
use wolf_render::font_engine::DeferredGlyph;
use wolf_render::screen_mask::{SceneMask, ScreenMask};
use wolf_render::{
    AttachView, AttachedPictures, AudioLevels, AudioStatus, AudioTelemetry, BilinearCache,
    Camera2D, ChoiceFade, ChoiceLayout, ChoiceLook, ChoicePart, ChoicePlacement, Color,
    ContinueIconPlacement, ContinueIconState, ContinueLook, CursorLook, CursorPulse, DiagnosticHud,
    EntryColors, FONT_SLOTS, FilteredTextureCache, Fog, FontEngine, FrameBuffer, HudView,
    InlineImages, MessageOrigin, OverlayCanvas, Panorama, PerfStats, PhaseTimes, PictureLayer,
    PictureOrder, PictureSlot, PictureStack, Preedit, RenderEntity, Scene, SceneInsets, SceneTone,
    Shadow, SheetLayout, SheetOverlays, StreamProgress, TapRing, TextPictureCache, Texture,
    TileMapView, ToneSplit, WindowSkin, WindowStyle, apply_rule_transition, apply_screen_flash,
    apply_transition, choice_image_widths, message_window_rect, render_choices_part,
    render_key_input_at, render_message, render_scene_stacked_toned, render_scene_with_toned,
    shadow_texture,
};

use crate::assets::{
    AssetLoader, LoadedGame, MapAssets, crop_texture_divided, event_sheet_paths, inline_image_size,
    load_inline_image, load_picture_texture, load_textures, load_textures_ahead,
    picture_image_size_divided,
};
use crate::files::{GameFiles, MemoryGameFolder, data_path};
use crate::fonts::{FontFace, FontLibrary, HostFonts, assign_fonts_on_demand, primary_face};
use crate::pointer::{PointerInput, Swipe, Tap};
use crate::probe::{
    Explored, Explorer, ProbeBudget, ProbeFailure, ProbeLog, ProbeReplay, ProbeResult,
    probe_tap_path, waits_for_basic_keys,
};
use crate::refusal::{ProtectionGuard, Refusal};
use crate::settings::{CameraSmoothing, TapDashMode};
use crate::speech::{SpeechEngine, SpeechSlot};
use crate::target::target_for;
use crate::text_entry::{EntryKey, TextEntry};
use crate::texture_cache::PictureBudget;
use crate::touch_map::{DragMode, ScreenSignature, TouchMap};
use videos::{VideoMeta, Videos, is_playable_video_file, probe_video};

mod bug_bundle;
mod diagnostics;
mod font_slots;
mod gameplay;
use gameplay::Placement;
#[cfg(feature = "gpu")]
mod gpu_frame;
mod hotkeys;
mod input_ring;
#[cfg(feature = "mem-stats")]
mod mem_report;
mod prepared;
mod presentation;
mod render;
mod restart;
mod save_manager;
mod savestate;
mod scene_characters;
mod sprites;
#[cfg(test)]
mod tests;
mod touch;
mod trace_ring;
pub use trace_ring::{TRACE_RING_CAPACITY, TraceRingSink};
#[cfg(not(target_arch = "wasm32"))]
mod video_worker;
mod videos;

pub use bug_bundle::{
    BUG_BUNDLE_SCHEMA_VERSION, BUNDLE_INPUT, BUNDLE_MANIFEST, BUNDLE_MOUSE, BUNDLE_PRE_STATE,
    BUNDLE_REPORT, BUNDLE_SCREENSHOT, BUNDLE_STATE, BundleExtract, PRE_STATE_INTERVAL_TICKS,
    extract_state_from_bundle, is_bug_bundle,
};
pub use input_ring::{INPUT_RING_CAPACITY, InputRing};
pub use prepared::EnginePrep;
pub use savestate::{COMPRESSED_STATE_MAGIC, StateRestoreError, StateRestoreReport};

/// Simulation ticks each autotile animation frame is shown for.
pub const TICKS_PER_AUTOTILE_FRAME: u32 = 16;

/// Ticks the blank screen of a load on the first tick lasts at most: the game shows nothing of its
/// own in all that time only when it has nothing to show.
const BOOT_VEIL_MAX_TICKS: u64 = 90;
/// Ticks the message window's continue marker stays shown, then hidden.
pub const TICKS_PER_INDICATOR_BLINK: u64 = 30;
/// System variable 22 "Choice Cursor Blend Mode (0: Normal / 1: Add)"
/// (Game.exe stores it clamped to `0..=3`; the choice
/// window adds the cursor when it is not 0).
pub const SYSTEM_CURSOR_BLEND: u32 = 22;
/// System variable 21 "Text Shadow?": text is drawn with a one-pixel drop
/// shadow while it is not 0.
pub const SYSTEM_TEXT_SHADOW: u32 = 21;
/// The windows' scale over a small game's scene ([`EngineHost::use_high_res_ui`]).
pub const HIGH_RES_UI_SCALE: u32 = 2;
/// The largest game [`EngineHost::use_high_res_ui`] enlarges.
const SMALL_GAME_WIDTH: u32 = 320;

/// How many times larger than a `width` x `height` game's screen Game.exe draws its windows
/// and text: [`HIGH_RES_UI_SCALE`] for a game no larger than 320 x 240 (blitted 2x to a
/// 640 x 480 back buffer), 1 for a larger one.
pub(crate) fn native_text_scale(width: u32, height: u32) -> u32 {
    if width <= SMALL_GAME_WIDTH && height <= SMALL_GAME_HEIGHT {
        HIGH_RES_UI_SCALE
    } else {
        1
    }
}
const SMALL_GAME_HEIGHT: u32 = 240;
/// Panorama speeds are in 1/8 pixels per tick.
const PANORAMA_SPEED_UNITS: f32 = 8.0;

/// Where [`EngineHost`] sends its warnings (skipped commands, missing
/// images, failed transfers), one message at a time, without the
/// `warning: ` prefix.
pub type WarningSink = Box<dyn Fn(&str)>;

/// The default [`WarningSink`]: `warning: <message>` on stderr.
fn warn_to_stderr(message: &str) {
    eprintln!("warning: {message}");
}

/// What kind of defect an [`EngineFault`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaultCategory {
    /// A picture file the game asked for could not be found.
    MissingPicture,
    /// A character sheet could not be found.
    MissingSprite,
    /// Another image (tileset, panorama, fog or shadow) could not be found.
    MissingImage,
    /// A sound or music file could not be found.
    MissingAudio,
    /// An event command the interpreter does not implement.
    SkippedOpcode,
    /// A script asked for something the game cannot do (a transfer to a map
    /// that is not there).
    ScriptError,
    /// An event or a forced route that never ends.
    Hang,
}

impl FaultCategory {
    /// The name the error log and the overlay show.
    pub const fn name(self) -> &'static str {
        match self {
            Self::MissingPicture => "MissingPicture",
            Self::MissingSprite => "MissingSprite",
            Self::MissingImage => "MissingImage",
            Self::MissingAudio => "MissingAudio",
            Self::SkippedOpcode => "SkippedOpcode",
            Self::ScriptError => "ScriptError",
            Self::Hang => "Hang",
        }
    }
}

impl FaultCategory {
    /// Whether the defect is the game's gap more than the engine's: a
    /// character sheet or an image (a tileset's, a panorama's, an icon) that a
    /// game names and that is in no copy of the game. The engine stands in
    /// with a blank one; the audit tools list the gap and do not fail on it.
    pub const fn is_warning(self) -> bool {
        matches!(self, Self::MissingSprite | Self::MissingImage)
    }
}

impl fmt::Display for FaultCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A defect the engine met while running a game, with where it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFault {
    /// [`EngineHost::tick_count`] when it was recorded.
    pub tick: u64,
    /// The map the hero was on.
    pub map_id: u32,
    /// The hero's tile.
    pub tile: (i32, i32),
    /// What kind of defect it is.
    pub category: FaultCategory,
    /// A one-line description of the defect.
    pub message: String,
}

impl EngineFault {
    /// The overlay's line for the fault, without a timestamp.
    pub fn summary(&self) -> String {
        format!(
            "T{} Map {} ({}, {}) {}: {}",
            self.tick, self.map_id, self.tile.0, self.tile.1, self.category, self.message
        )
    }

    /// The error log's line for the fault, stamped `timestamp`:
    /// `[<timestamp>] [Tick <tick>] [Map <id> at (<x>, <y>)] [<Category>] <message>`.
    pub fn log_line(&self, timestamp: &str) -> String {
        format!(
            "[{timestamp}] [Tick {}] [Map {} at ({}, {})] [{}] {}",
            self.tick, self.map_id, self.tile.0, self.tile.1, self.category, self.message
        )
    }
}

/// `seconds` since the Unix epoch as the date and time of day in UTC: year, month (1..=12), day
/// (1..=31), hour, minute and second, the order of system variables 77 to 82.
fn civil_from_seconds(seconds: u64) -> [i32; 6] {
    let days = i64::try_from(seconds / 86_400).unwrap_or(i64::MAX / 2);
    let rest = seconds % 86_400;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let small = |n: i64| i32::try_from(n).unwrap_or(i32::MAX);
    [
        small(year),
        small(month),
        small(day),
        small(i64::try_from(rest / 3_600).unwrap_or(0)),
        small(i64::try_from(rest % 3_600 / 60).unwrap_or(0)),
        small(i64::try_from(rest % 60).unwrap_or(0)),
    ]
}

/// `seconds` since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ` (UTC).
fn utc_timestamp(seconds: u64) -> String {
    let [year, month, day, hour, minute, second] = civil_from_seconds(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The date and time system variables 77 to 82 read now: year, month, day, hour, minute, second
/// (UTC: the standard library has no time zone to read).
#[cfg(not(target_arch = "wasm32"))]
fn current_date_time() -> [i32; 6] {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    civil_from_seconds(seconds)
}

/// The browser has no clock to read without a script: a fixed date, not the 0 that games read as
/// "no clock".
#[cfg(target_arch = "wasm32")]
fn current_date_time() -> [i32; 6] {
    [2026, 1, 1, 0, 0, 0]
}

/// The current time for the error log; the browser has no clock to read
/// without a script, and writes no log.
#[cfg(not(target_arch = "wasm32"))]
fn log_timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    utc_timestamp(seconds)
}

#[cfg(target_arch = "wasm32")]
fn log_timestamp() -> String {
    utc_timestamp(0)
}

/// Faults the overlay lists.
const HUD_RECENT_FAULTS: usize = 8;
/// How many lines of the session log the panel's bug report ends with.
const HUD_REPORT_LOG_LINES: usize = 200;

/// Why a map transfer was not carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    /// The game runs on synthetic assets, with no maps to load.
    NoDataDirectory,
    /// Map `map_id` could not be resolved, read or parsed.
    MapNotFound {
        /// The map that was asked for.
        map_id: u32,
    },
    /// `(x, y)` lies outside the destination map.
    OutOfBounds {
        /// The destination map.
        map_id: u32,
        /// The destination column, in tiles.
        x: i32,
        /// The destination row, in tiles.
        y: i32,
    },
    /// Map `map_id` is in a streamed game's archive and has not been fetched
    /// yet ([`GameFiles::is_pending`]).
    PendingHydration {
        /// The map that is not fetched yet.
        map_id: u32,
    },
}

/// A hero transfer waiting for its map to be fetched. The game holds still
/// ([`EngineHost::step`] does nothing) until [`EngineHost::resume_pending_transfer`]
/// carries it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingTransfer {
    /// The map the hero is going to.
    pub target_map_id: u32,
    /// Where the hero lands, in half tiles.
    pub at: HalfPoint,
}

/// What follows a hero transfer that command 220 or 174 made, once the hero is
/// on the other map (or the transfer was skipped).
#[derive(Debug)]
enum FollowUp {
    /// Command 220 loaded a save: its tiles and actors replace the map's, and
    /// the hero faces `direction` (a numpad digit) with the opacity and the move speed the save
    /// held (`None`: an engine save, which leaves them).
    LoadedGame {
        events: Vec<wolf_core::SavedEvent>,
        tiles: Option<wolf_core::MapTiles>,
        direction: u8,
        hero_opacity: Option<u8>,
        hero_move_speed: Option<u8>,
        /// The hero's height off the ground as the save holds it; `None` leaves hers.
        hero_height: Option<i32>,
        followers: Vec<wolf_core::FollowerPlace>,
        /// The characters the screen mask clips, as the save flags them; `None` leaves the
        /// flags as they are.
        masked_characters: Option<std::collections::BTreeSet<i32>>,
        /// The loaded system variable 66: the panorama the save shows, over the one the loaded
        /// map's settings pick. `None` for a save that holds no value for it (an engine save
        /// made before the variable was kept), which leaves the map's pick.
        panorama: Option<i32>,
    },
    /// Command 174: the start map is on screen as a new game's.
    ReturnToTitle,
}

/// Picture sizes for command 124: images read from the game's `Data`
/// folder (once each), text laid out as the renderer draws it.
/// The size of each picture file asked about or loaded, by file name (`None`: not an image
/// that loads), shared by the host and its picture metrics.
type ImageSizes = Rc<RefCell<HashMap<String, Option<(u32, u32)>>>>;

struct FileMetrics {
    files: Option<Arc<dyn GameFiles>>,
    fonts: Rc<RefCell<FontEngine>>,
    /// System variable 8, kept current by the host ([`EngineHost::sync_metrics_base_font_size`])
    /// so text pictures measure at the size the renderer draws them, even headless.
    base_font_size: Rc<Cell<u32>>,
    /// How many times larger than its logical screen Game.exe draws the game's text
    /// ([`native_text_scale`]): text pictures measure at that scale, whatever scale the host
    /// shows them at.
    text_scale: u32,
    /// Shared with [`EngineHost::image_dimensions`], which records the pictures it loads.
    image_sizes: ImageSizes,
    inline_sizes: RefCell<HashMap<InlineImage, Option<(u32, u32)>>>,
    /// The size and length of each video file asked about, read once.
    video_metas: RefCell<HashMap<String, Option<VideoMeta>>>,
    /// Where each playing video is, in milliseconds ([`Videos::positions`]).
    video_positions: Rc<RefCell<HashMap<String, i32>>>,
}

impl FileMetrics {
    /// The size and length of the Ogg video `file`, `None` when it is not a
    /// video the host plays.
    fn video_meta(&self, file: &str) -> Option<VideoMeta> {
        if let Some(&meta) = self.video_metas.borrow().get(file) {
            return meta;
        }
        let meta = self
            .files
            .as_deref()
            .and_then(|files| probe_video(files, file));
        self.video_metas.borrow_mut().insert(file.to_owned(), meta);
        meta
    }

    /// The size of an icon's or inline image's file, read once.
    fn inline_size(&self, image: &InlineImage) -> Option<(u32, u32)> {
        if let Some(&size) = self.inline_sizes.borrow().get(image) {
            return size;
        }
        let size = self
            .files
            .as_deref()
            .and_then(|files| inline_image_size(files, image));
        self.inline_sizes.borrow_mut().insert(image.clone(), size);
        size
    }
}

impl PictureMetrics for FileMetrics {
    fn set_base_font_size(&self, size: u32) {
        self.base_font_size.set(size);
    }

    fn image_size(&self, file: &str) -> Option<(u32, u32)> {
        self.divided_image_size(file, (1, 1))
    }

    fn divided_image_size(&self, file: &str, divisions: (u32, u32)) -> Option<(u32, u32)> {
        if is_playable_video_file(file) {
            return self.video_meta(file).map(|meta| meta.size);
        }
        // Cached by file name, as the texture is: a tagged file shown with two different
        // divisions measures as it did for the first.
        if let Some(&size) = self.image_sizes.borrow().get(file) {
            return size;
        }
        let size = self
            .files
            .as_deref()
            .and_then(|files| picture_image_size_divided(files, file, divisions));
        self.image_sizes.borrow_mut().insert(file.to_owned(), size);
        size
    }

    fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
        let mut fonts = self.fonts.borrow_mut();
        fonts.set_base_size(self.base_font_size.get());
        wolf_render::picture::text_size_scaled(
            &fonts,
            text,
            |image| self.inline_size(image),
            self.text_scale,
        )
    }

    fn video_timing(&self, _id: i32, file: &str) -> Option<(i32, i32)> {
        if !is_playable_video_file(file) {
            return None;
        }
        let meta = self.video_meta(file)?;
        let position = self
            .video_positions
            .borrow()
            .get(file)
            .copied()
            .unwrap_or(0);
        Some((position, meta.duration_ms))
    }
}

/// Whether `file` is a movie: a picture that names one is drawn as nothing,
/// unless it is an `.ogv`, `.mp4` or `.avi` video the host plays ([`videos`]).
fn is_video_file(file: &str) -> bool {
    let Some((_, extension)) = file.rsplit_once('.') else {
        return false;
    };
    ["ogv", "mp4", "avi", "wmv"]
        .iter()
        .any(|video| extension.eq_ignore_ascii_case(video))
}

/// The file `picture` is drawn from, none for the names of windows
/// Game.exe draws itself.
fn drawn_by_file(picture: &Picture) -> Option<&str> {
    match &picture.source {
        PictureSource::Window { file, .. } if wolf_render::picture::shape(file).is_some() => None,
        source => source.file().filter(|file| !file.is_empty()),
    }
}

/// The pictures that dynamic screenshots stand in for: Game.exe captures the
/// back buffer for them and reads no file.
const SCREENSHOT_PICTURES: [&str; 2] = ["<SCREENSHOT>", "<MAP_SCREENSHOT>"];

/// Whether a picture draws something now, or fades toward drawing something:
/// Game.exe keeps no surface for the others, so the host decodes none.
fn is_picture_active_and_visible(picture: &Picture) -> bool {
    picture.look.opacity > 0 || (picture.is_moving() && picture.target().opacity > 0)
}

/// The icons (`\i[n]`) and images (`\img[path]`) of `text`, in order.
fn inline_images(text: &ExpandedText) -> impl Iterator<Item = &InlineImage> + '_ {
    text.lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter_map(|span| match span {
            TextSpan::Image(image) => Some(image),
            _ => None,
        })
}

/// How far from a tapped event, in tiles by Manhattan distance, the hero may stand to talk to
/// it ([`EngineHost::start_tap_to_walk`]).
const TAP_INTERACT_RADIUS: i32 = 3;
/// How many ticks the host's tap walk stays out of the way after the last tick in which a game
/// read the mouse (command 123, device 3). A game's mouse read may run only every few frames or
/// only while a switch is on, so a bare per-tick flag would let the tap walk flicker back in
/// between the reads. An `EASYWolf` host option, not Game.exe behaviour.
const MOUSE_OWNERSHIP_TICKS: u32 = 60;
/// How many ticks after a tap walk's tap a second one makes it run
/// ([`TapDashMode::DoubleTap`]). An `EASYWolf` host default.
const TAP_DASH_DOUBLE_TAP_TICKS: u64 = 30;
/// How far apart, in tiles by Manhattan distance, the two taps of a double tap may be: the
/// camera follows the hero, so the same spot of the screen may be the next tile by then.
const TAP_DASH_DOUBLE_TAP_TILES: u32 = 1;
/// How far from the hero, in tiles by Manhattan distance, a walk's goal must be for it to run
/// on its own ([`TapDashMode::AutoFar`]). An `EASYWolf` host default.
const TAP_DASH_FAR_TILES: u32 = 4;
/// How many stand tiles one tap searches a path to; the nearest to the hero go first.
const TAP_INTERACT_SEARCHES: usize = 12;
/// The facings a stand tile is tried with, which is also their order of preference.
const TAP_INTERACT_FACINGS: [Direction; 4] = [
    Direction::Up,
    Direction::Down,
    Direction::Left,
    Direction::Right,
];

/// What a tap on a map event makes of the hero's walk: where it ends, which way the hero faces
/// there, and the event it presses Confirm for ([`EngineHost::start_tap_to_walk`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapInteraction {
    /// The index of the event in the map's list.
    pub event: usize,
    /// The tile the hero stands on to talk to it.
    pub stand: (i32, i32),
    /// The way the hero faces there.
    pub facing: Direction,
    /// The tapped tile, which the event holds.
    pub tile: (i32, i32),
}

/// How hard the operating system asks the app to give memory back. A front end maps the platform's
/// own signal (Android's `onTrimMemory` levels) to one of these and calls
/// [`crate::EngineHost::trim_memory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryPressureLevel {
    /// Moderate background pressure (`TRIM_MEMORY_RUNNING_MODERATE`, `TRIM_MEMORY_BACKGROUND`).
    Moderate,
    /// Severe memory pressure (`TRIM_MEMORY_RUNNING_LOW`, `TRIM_MEMORY_RUNNING_CRITICAL`).
    Critical,
    /// The application's UI is completely hidden (`TRIM_MEMORY_UI_HIDDEN`,
    /// `TRIM_MEMORY_COMPLETE`).
    Hidden,
}

/// All game state of the vertical slice. Hosts set [`EngineHost::input`],
/// call [`EngineHost::step`] at the fixed tick rate, and present
/// [`EngineHost::framebuffer`] after [`EngineHost::render`].
pub struct EngineHost {
    /// The hero: tile position, facing and walk state.
    pub player: Player,
    /// The map being played.
    pub map: WolfMap,
    /// The tile set of the map.
    pub tileset: WolfTileSet,
    /// The base tile set image.
    pub base_texture: Texture,
    /// Autotile images by autotile number - 1.
    pub autotile_textures: Vec<Option<Texture>>,
    /// Animation frame drawn for every autotile: advances once every
    /// [`TICKS_PER_AUTOTILE_FRAME`] ticks of [`EngineHost::tick_count`].
    pub autotile_frame: u32,
    /// Simulation ticks run by [`EngineHost::step`], wrapping on overflow.
    pub tick_count: u64,
    /// A load on the first tick is fading in: frames are drawn blank until the fade ends and the
    /// game shows more pictures than it held once the load had settled
    /// ([`EngineHost::render`]).
    boot_veil: bool,
    /// The pictures the game held on the tick after the load, once there was one.
    boot_veil_pictures: Option<usize>,
    /// The veil was raised by a busy autorun event on the first tick (not a load): it also
    /// lowers when that autorun opens a UI, transfers or ends.
    boot_veil_autorun: bool,
    /// The picture `Game.dat` names for the start, drawn over the screen while the boot veil is up.
    boot_loading_texture: Option<Texture>,
    /// System variables 28 to 31 (elapsed frames, play time, frame rate).
    play_time: PlayTime,
    /// The host's monotonic clock for the play time; without one only
    /// variable 28 counts.
    clock: Option<Rc<dyn MonotonicClock>>,
    /// The hero's sheet; `None` while the hero has no graphic.
    pub player_texture: Option<Texture>,
    /// The party leader's sprite file the player texture was loaded from
    /// (command 270); empty until events set one.
    leader_sprite: String,
    /// How the leader's sheet is laid out, from the name of its file
    /// ([`SheetLayout::from_path`]).
    pub leader_layout: SheetLayout,
    /// The leader's sheet is in the game's archive and not fetched yet: it is
    /// asked for again every frame until it is here.
    leader_waiting: bool,
    /// The sprite files of party slots 1..=5 the follower textures were
    /// loaded from (command 270); empty for an unused slot.
    follower_sprites: [String; FOLLOWER_COUNT],
    /// As [`Self::leader_layout`], by party slot - 1.
    pub follower_layouts: [SheetLayout; FOLLOWER_COUNT],
    /// As [`Self::leader_waiting`], by party slot - 1.
    follower_waiting: [bool; FOLLOWER_COUNT],
    /// The followers' sheets by party slot - 1; `None` for an unused slot
    /// or a sprite that could not be loaded.
    follower_textures: [Option<Texture>; FOLLOWER_COUNT],
    /// Character sheets of the map's events, by page `graphic_name`.
    pub event_textures: HashMap<String, Texture>,
    /// Character sheet names (page graphics, route command 44's sheets)
    /// whose files are in the game's archive and not fetched yet.
    waiting_sheets: Vec<String>,
    /// Character sheets no file could be found for, so they are tried once.
    missing_sprites: HashSet<String>,
    /// Shadow images by shadow number (`SysDataBase` type 9), empty when
    /// the game casts no shadows (Game.dat settings byte 5).
    pub shadow_textures: Vec<Option<Texture>>,
    /// The camera that follows the hero over the map.
    pub camera: Camera2D,
    /// The map's panorama (遠景画像) and its image, drawn beneath the
    /// tilemap; a map may keep the previous one.
    pub panorama_spec: Option<MapPanoramaSpec>,
    /// The panorama's image, `None` when the map has none or it did not load.
    pub panorama_texture: Option<Texture>,
    /// The panorama's auto-scroll so far, in pixels.
    pub panorama_accum: (f32, f32),
    /// The value of system variable 66 (panorama number) last applied: a
    /// script's write that differs from it switches the panorama
    /// ([`Self::update_panorama`]).
    panorama_number: i32,
    /// The fog layer (system variables 61 to 65): its scroll state and its
    /// image, drawn over the whole map scene. Not part of a save: the
    /// variables are, and the fog loads again from variable 61.
    pub fog: FogLayer,
    /// The fog layer's image, `None` when no fog is set or it did not load.
    pub fog_texture: Option<Texture>,
    /// The frame at the game's logical resolution.
    pub framebuffer: FrameBuffer,
    /// The shape (width over height) of the screen the frame is shown on, while the player has
    /// "Extend Map" on: the map is then drawn past the game's own frame ([`Self::extended_frame`]).
    /// `None` draws nothing extra.
    extend_aspect: Option<f32>,
    /// The map scene drawn for [`Self::extend_aspect`], at the game's resolution; `None` when the
    /// last frame had no use for it.
    extended_scene: Option<FrameBuffer>,
    /// [`Self::extended_frame`]'s frame, kept to reuse its allocation.
    extended_output: FrameBuffer,
    /// Input applied on the next [`EngineHost::step`].
    pub input: InputSnapshot,
    /// The edge of one map tile, in pixels.
    pub tile_size: u32,
    /// The color the frame is cleared to before the scene is drawn.
    pub clear_color: Color,
    /// Map events started by the player, and the one running.
    pub events: EventRunner,
    /// The `Data` folder maps and images are loaded from as the game runs;
    /// `None` for a synthetic game.
    pub files: Option<Arc<dyn GameFiles>>,
    /// A hero transfer waiting for its map to be fetched.
    pending_transfer: Option<PendingTransfer>,
    /// What to do once the pending transfer is carried out or given up on.
    pending_follow_up: Option<FollowUp>,
    /// How the pending transfer takes a position off its map.
    pending_placement: Placement,
    /// Plays sound effects and music; silent ([`NullAudio`]) until a host
    /// installs a backend with [`EngineHost::set_audio`].
    pub audio: Box<dyn AudioEngine>,
    /// Times music fades, background sounds and delayed sound effects
    /// (command 140, map music) for [`Self::audio`].
    pub mixer: AudioMixer,
    /// The voice installed with [`EngineHost::set_speech_engine`].
    speech: SpeechSlot,
    /// Images of the pictures shown so far, by file name.
    pub picture_textures: HashMap<String, Texture>,
    /// The images the screen mask's writes (command 290 target 3 types 5 / 6) read, by file
    /// name; `None` for one not found.
    pub(crate) mask_textures: HashMap<String, Option<Texture>>,
    /// The screen mask rasterized from its writes at a screen size, kept while both stay the
    /// same ([`Self::sync_screen_mask`]).
    pub(crate) screen_mask: Option<(Vec<MaskOp>, (u32, u32), ScreenMask)>,
    /// The bilinear-stretched cells of pictures that keep their size, drawn from instead of mixed
    /// again every frame. Holds nothing for a file whose [`Self::picture_textures`] entry was
    /// replaced or dropped.
    pub(super) bilinear_cache: RefCell<BilinearCache>,
    /// The images of the filtered file pictures, filled before each frame. Holds nothing for a
    /// file whose [`Self::picture_textures`] entry was replaced or dropped.
    pub(super) filtered_pictures: FilteredTextureCache,
    /// The text pictures laid out and drawn in earlier frames, drawn from while their text, the
    /// fonts and their icons stay the same; the entries of pictures a frame did not draw are
    /// dropped at its end.
    pub(super) text_cache: RefCell<TextPictureCache>,
    /// The size of every picture file asked about or loaded, by file name, shared with the
    /// picture metrics (command 124 and the mouse hit test): a loaded picture's size is known
    /// without reading its file again.
    image_dimensions: ImageSizes,
    /// System variable 8 as last synced for the picture metrics.
    metrics_base_font_size: Rc<Cell<u32>>,
    /// The list of the characters drawn, empty between frames, kept for its allocation
    /// ([`recycle`]).
    entity_scratch: Vec<RenderEntity<'static>>,
    /// The character each entity of the scene draws, beside the entities
    /// ([`EngineHost::collect_world_entities`]); empty between frames, kept for its allocation.
    owner_scratch: Vec<RouteTarget>,
    /// The pictures attached to the characters (command 290 type 52) placed for the frame being
    /// drawn ([`EngineHost::place_attached_pictures`]).
    attached_pictures: AttachedPictures,
    /// The logical frame and its copy that retro windows are drawn on and compared with, kept
    /// between frames for their allocations.
    retro_frames: (FrameBuffer, FrameBuffer),
    /// The retro windows' glyphs of the last frame, kept for the allocation.
    deferred_glyphs: Vec<DeferredGlyph>,
    /// How many bytes of [`Self::picture_textures`] are kept, and which are dropped first.
    picture_budget: PictureBudget,
    /// Picture files that failed to load, so they are tried once.
    missing_pictures: HashSet<String>,
    /// The Ogg Theora videos playing as pictures.
    videos: Videos,
    /// The message and choice windows' images (`SysDataBase` type 10).
    pub window_skin: WindowSkin,
    /// The choice cursor's pulse, stepped every tick.
    cursor_pulse: CursorPulse,
    /// The choice window's fade, stepped every tick.
    choice_fade: ChoiceFade,
    /// The continue icon's animation, stepped every tick.
    continue_icon: ContinueIconState,
    /// Where automatic choice windows are centered
    /// ([`SystemInfo::choice_center`]).
    choice_center: (i32, i32),
    /// Stretched pictures and the zoomed map are filtered bilinearly
    /// ([`SystemInfo::picture_bilinear`]).
    picture_bilinear: bool,
    /// Data below version 2.30: the choice window is sized from the tile
    /// size ([`SystemInfo::legacy_choice_window`]).
    legacy_choice_window: bool,
    /// Where pictures are drawn against the scene and the windows; the game's
    /// own order ([`SystemInfo::legacy_windows`]), a host may override it.
    pub picture_order: PictureOrder,
    /// Icon (`\i[n]`) and inline (`\img[path]`) images of the texts shown
    /// so far.
    pub inline_images: InlineImages,
    /// Icons and images that failed to load, so they are tried once.
    missing_images: HashSet<InlineImage>,
    /// Every command events skipped, in the order first met; each is also
    /// warned of once.
    pub skipped: Vec<UnsupportedCommand>,
    /// The behavior anomalies counted since the last [`Self::take_anomalies`].
    anomalies: AnomalyCounters,
    /// Every defect met so far, in the order recorded
    /// ([`Self::record_fault`]).
    pub faults: Vec<EngineFault>,
    /// The developer trace ring and the handle it was attached with
    /// ([`Self::set_trace_ring_enabled`]); `None` while off.
    trace_ring: Option<(Rc<RefCell<TraceRingSink>>, wolf_core::TraceHandle)>,
    /// Developer Mode's input ring and rolling pre-states
    /// ([`Self::set_developer_recording_enabled`]); `None` while off.
    developer_recording: Option<Box<bug_bundle::DeveloperRecording>>,
    /// When set, each fault is also appended to this file as a line of text.
    pub error_log_path: Option<PathBuf>,
    /// Receives the warnings; stderr until [`Self::set_warning_sink`].
    warn: WarningSink,
    /// The frame shown when command 161 froze the screen: shown
    /// while frozen, then laid over the scene while command 162 fades it.
    frozen_frame: Option<FrameBuffer>,
    /// Counts the frames [`Self::frozen_frame`] took, so the GPU path loads each into VRAM once.
    frozen_epoch: u64,
    /// The hardware scene rasterizer's renderer and what its frames keep.
    #[cfg(feature = "gpu")]
    gpu: gpu_frame::GpuFrames,
    /// The game's files as the front end opened them, which a restart reads again.
    boot_files: Option<Arc<dyn GameFiles>>,
    /// The launch arguments of a restart the last tick asked for.
    pending_restart: Option<String>,
    /// Rule images of command 160 by file, `None` for files that failed to
    /// load (tried once; the transition is then a crossfade).
    transition_images: HashMap<String, Option<Texture>>,
    /// What a keyboard input (command 122 source 3) gets without the input
    /// box ([`Self::interactive_text_input`] off, as in headless runs): this
    /// text, or a cancel when `None` (the default).
    pub text_input_answer: Option<String>,
    /// Whether keyboard inputs open [`Self::text_entry`] and wait for the
    /// player (the windowed host) instead of [`Self::text_input_answer`].
    pub interactive_text_input: bool,
    /// The input box while a keyboard input waits on the player.
    pub text_entry: Option<TextEntry>,
    /// Command 175 ended the game: the platform shell quits.
    pub should_exit: bool,
    /// Why the engine stopped the game on its own, if it did: the game read
    /// protected data that is not a font. [`Self::should_exit`] is set with it,
    /// and the shell tells the player the refusal.
    pub halted_by: Option<Refusal>,
    /// The guard on the game's files, to learn whether a read met protected data.
    protection_guard: Option<Arc<ProtectionGuard>>,
    /// The read-ahead cache below the guard: the files a map refers to are read on worker threads
    /// when it is entered ([`Self::prefetch_scene`]).
    warm_files: Option<Arc<crate::WarmFiles>>,
    /// How many times the game has gone back to its title (command 174), so
    /// that a shell can tell a restart from a game still running.
    pub title_returns: u32,
    /// The game's "Default Character Movement Unit" (Game.dat settings
    /// byte 8), which [`Self::use_game_step_unit`] restores.
    game_step_unit: StepUnit,
    /// How many times larger than the scene the windows and their text are
    /// drawn (1: on the scene itself); see [`Self::use_high_res_ui`].
    ui_scale: u32,
    /// The scene enlarged [`Self::ui_scale`] times with the windows drawn
    /// over it; unused while that is 1.
    presentation: FrameBuffer,
    /// The fonts text is measured and drawn with; shared with the
    /// picture metrics, which lay texts out as the renderer draws them.
    pub fonts: Rc<RefCell<FontEngine>>,
    /// The font families `Game.dat` names, by slot.
    font_names: [String; FONT_SLOTS],
    /// The fonts `Game.dat` names, which an emptied font system string gives back.
    default_font_names: [String; FONT_SLOTS],
    /// The font system strings last applied ([`EngineHost::sync_font_slots`]).
    font_overrides: [String; wolf_core::system_info::FONT_SYSTEM_STRINGS.len()],
    /// Where and on which map a new game begins, and the system variables
    /// it starts with, for command 174.
    start: GameStart,
    /// The fonts of the game's `Data` folder, and the host's once a front
    /// end asks for them ([`Self::use_system_fonts`]).
    game_fonts: FontLibrary,
    system_fonts: Option<HostFonts>,
    /// The developer panel a front end opens with its keys, clicks or gestures,
    /// drawn at window resolution over every frame while a tab is open
    /// ([`Self::render_diagnostic_overlay`]).
    pub hud: DiagnosticHud,
    /// The player's volume sliders and `SoundFont`, for the panel's audio tab
    /// ([`Self::set_audio_levels`]).
    audio_levels: Option<AudioLevels>,
    soundfont_name: Option<String>,
    /// What the overlay shows of the timing, set by [`Self::record_ticks`]
    /// and [`Self::record_draw`].
    perf: PerfStats,
    /// The phases of the frame being made: the ticks since the last render, then the render's
    /// own; published to [`Self::perf`] when the render ends.
    phase_work: PhaseTimes,
    /// How far a streamed game's background download has got, for the
    /// overlay ([`Self::set_stream_progress`]).
    stream: Option<StreamProgress>,
    /// The current [`PERF_WINDOW`]: when it began, and the ticks and draws counted since.
    perf_window: PerfWindow,
    /// The frame rate the game is configured to run at (`Game.dat`), which the overlay tints the
    /// measured rate against.
    target_fps: u32,
    /// Counts the frames [`Self::render`] has produced, and the changes of the shown frame: a front
    /// end that has uploaded the frame of generation `n` need not upload it again. It starts
    /// from a number of its own for each host ([`next_generation_base`]), so that a front end
    /// that goes from one game to the next never mistakes the frame of the new one for the frame
    /// it uploaded of the old.
    frame_generation: u64,
    /// What the output stream reports of its timing, for the overlay and the panel
    /// ([`Self::set_audio_telemetry`]).
    audio_telemetry: Option<AudioTelemetry>,
    /// Whether a click or tap on the map walks the hero to that tile (an
    /// engine feature: Game.exe has no such input). On by default, and
    /// idle while a game reads the mouse itself (`MOUSE_OWNERSHIP_TICKS`).
    pub tap_to_walk: bool,
    /// Whether a frame drawn between two ticks ([`Self::render_frame_at`]) shows motion part of
    /// the way from one to the next (the "Frame Interpolation" setting). On by default.
    pub frame_interpolation: bool,
    /// Whether the map scrolls in steps of a display pixel instead of a game pixel (the
    /// "Subpixel Scrolling" setting). On by default. It takes effect on the frames a GPU
    /// renderer draws for a display size given to [`Self::render_frame_at`]; the others are
    /// drawn at the game's resolution.
    pub subpixel_scrolling: bool,
    /// How much the drawn camera eases behind the game's (the "Camera Smoothing" setting). It
    /// changes only what is shown. Off by default; it moves on only in
    /// [`Self::render_frame_at`], by the time that is given.
    pub camera_smoothing: CameraSmoothing,
    /// The last two ticks and the drawn camera, for frames between ticks.
    motion: presentation::MotionState,
    /// Ticks left in which a game that read the mouse still owns the clicks; reset to
    /// [`MOUSE_OWNERSHIP_TICKS`] by each tick that reads it.
    mouse_hold: u32,
    /// Whether a tap that starts a walk ([`Self::tap_to_walk`]) on a map event the action key can
    /// start walks to it and talks to it; see [`Self::start_tap_to_walk`]. An `EASYWolf` host
    /// option, not Game.exe behaviour. On by default. Not persisted yet: the player settings
    /// will make it a saved setting.
    pub tap_interact: bool,
    /// The event the tap walk in progress is going to talk to.
    tap_interaction: Option<TapInteraction>,
    /// The route [`Self::start_tap_to_walk`] gave the hero, while the hero
    /// is on it. The hero has one forced-route slot, so a route an event
    /// gives it meanwhile takes the slot; this copy tells the two apart.
    tap_route: Option<MovementRoute>,
    /// When a tap walk holds the Sub key, for the game's own dash script to run the hero (the
    /// host never sets the hero's speed). An `EASYWolf` host option, not Game.exe behaviour.
    pub tap_dash_mode: TapDashMode,
    /// The tap walk under way holds the Sub key.
    tap_dashing: bool,
    /// The tile and the tick of the last tap that started a walk on this map, which a second
    /// tap makes a double tap of.
    last_tap_walk: Option<((i32, i32), u64)>,
    /// The pulse on the tile the last tap sent the hero to; it lasts
    /// [`wolf_render::tap_ring::RING_FRAMES`] ticks, and a new tap replaces it.
    pub tap_ring: Option<TapRing>,
    /// The left button was down on the previous tick, to find a new press.
    mouse_was_down: bool,
    /// The main event was running on the previous tick, to find one that
    /// starts ([`Self::update_tap_to_walk`]). Parallel events do not count.
    event_was_running: bool,
    /// Tap assist, an `EASYWolf` host option and not Game.exe's behaviour: a
    /// tap ([`Self::assist_tap`]) anywhere while a message is shown, or on a
    /// choice row, is a Confirm press, a two-finger tap a Cancel press, for a game whose windows
    /// ignore the mouse (variable 73 at 0). Off here; the touch front ends
    /// turn it on.
    pub tap_assist: bool,
    /// A two-finger tap is a Cancel press (the "Two-Finger Cancel" setting). On by default.
    pub two_finger_cancel: bool,
    /// How long a still touch lasts before it is a right press, in milliseconds (the
    /// "Long-Press Time" setting); the front end hands it to its [`PointerInput`]
    /// ([`PointerInput::set_long_press_ms`]).
    pub long_press_ms: u32,
    /// How far a finger drags for one swipe press, in millimetres (the "Swipe Sensitivity"
    /// setting); the front end hands it to its [`PointerInput`]
    /// ([`PointerInput::set_swipe_step_mm`]).
    pub swipe_step_mm: f32,
    /// A tap in the margins around the game ([`Tap::Margin`]) advances a shown message (the
    /// "Margin Tap to Advance" setting), an `EASYWolf` host option. On by default.
    pub margin_taps: bool,
    /// Draw the blocked tiles over the map (the developer "Show Collision" setting).
    pub show_collision: bool,
    /// Draw each map event's ID over it (the developer "Show Event IDs" setting).
    pub show_event_ids: bool,
    /// Presses the assist made, which the next tick reads as Confirm and
    /// Cancel: `(confirm, cancel)`.
    assist_pulse: (bool, bool),
    /// Touch navigation, an `EASYWolf` host option and not Game.exe's
    /// behaviour: while a script screen waits for the basic keys
    /// ([`Self::script_ui_active`]), a drag ([`Self::assist_swipes`]) is
    /// direction presses and a tap ([`Self::assist_tap`]) is a Confirm press.
    /// Off here; the touch front ends turn it on. Not persisted yet: the
    /// player settings will make it a saved setting.
    pub touch_navigation: bool,
    /// Direction presses a drag made, not yet pressed; one goes in a tick,
    /// with a tick between two so a repeated direction is a new press.
    swipe_queue: VecDeque<Swipe>,
    /// A swipe press was made on the previous tick: this tick is the gap.
    swipe_gap: bool,
    /// The row (`None`: no row) a finger or the left button landed on, while it is down on a
    /// choice window; sliding to another row cancels the tap ([`Self::assist_choice_drag`]).
    choice_touch_row: Option<Option<usize>>,
    /// Ticks the presses queued have waited for a script screen that reads no key.
    swipe_stall: u32,
    /// Probe taps, an `EASYWolf` host option and not Game.exe's behaviour: on a
    /// script screen ([`Self::script_ui_active`]) a tap finds, by trying key
    /// presses on a copy of the game ([`crate::probe`]), where the screen's
    /// cursor can be put:
    /// - a tap inside the cursor's rectangle is one Confirm;
    /// - a tap on another reachable item presses the keys that move the cursor
    ///   there and nothing more (a second tap on it confirms);
    /// - a tap where nothing can be resolved does nothing, and the reason is
    ///   logged at debug level: no cursor found, an ambiguous cursor, outside
    ///   every reachable rectangle, an unsupported screen. A player confirms
    ///   there by swiping the cursor to the item and pressing the pad's Confirm
    ///   button (a two-finger tap is Cancel);
    /// - a drag moves the selection with the finger ([`Self::assist_drag`]).
    ///
    /// With it off a tap is a plain Confirm and a drag a stepped swipe (touch
    /// navigation). Default off in the engine; the front ends turn it on and the
    /// player's "Menu Tap Probing" setting (on by default) decides it from there.
    pub probe_taps: bool,
    /// What the probes did, for the tests and the measurement tool.
    probe_log: ProbeLog,
    /// The key presses of a probe found, while they are being pressed.
    probe_replay: Option<ProbeReplay>,
    /// Ticks one call of [`Self::step`] may run while those presses are made
    /// ([`REPLAY_TICKS_PER_STEP`]); 1 makes them one tick a call, at the pace of a held pad.
    pub replay_ticks_per_step: u32,
    /// The sound effects played since the replay began, so none plays twice.
    replay_sounds: Vec<wolf_core::audio::SoundEffect>,
    /// The map of the script screen last dragged on, being built or built.
    touch_map: TouchMap,
    /// The common event running the screen whose probe failed last, with the ticks left of the
    /// hover's cooldown ([`FAILED_PROBE_COOLDOWN_TICKS`]).
    failed_probe_root: Option<(Option<u32>, u32)>,
    /// How the finger dragging on a script screen is read.
    drag: DragMode,
    /// Where that finger is, in game pixels.
    drag_at: Option<(i32, i32)>,
    /// Haptic ticks made since the front end last asked ([`Self::take_haptics`]).
    haptics: u32,
}

/// How many ticks a hover leaves a script screen alone after the probe of its map failed
/// (half a second at 60 a second). A screen that redraws its pictures every few frames without
/// offering choices changes its picture signature at once, which drops the failed map and would
/// start a probe again for as long as the mouse rests over the window. An `EASYWolf` host rule.
const FAILED_PROBE_COOLDOWN_TICKS: u32 = 30;
/// Probes of a drag's map one tick may run at most, and the time they may take once the host
/// has a clock: a slow phone then does fewer, so the game does not hitch.
const MAP_PROBES_PER_TICK: u32 = 3;
/// Ticks one call of [`EngineHost::step`] runs at most while the presses of a tap-select or a
/// drag path are made: about half a second of game at 60 ticks a second. A path of the Sample's
/// screens (up to six presses, each a press and a few quiet ticks) takes 20 to 40 ticks, so a
/// distant item is reached in a frame or two; a longer path goes on in the next frame.
pub const REPLAY_TICKS_PER_STEP: u32 = 30;
/// Ticks the presses a drag queued wait for a busy script screen to read the keys again before
/// they are dropped (about two seconds).
const SWIPE_PATIENCE: u32 = 90;
const MAP_TICK_BUDGET_US: u64 = 4_000;

/// How long the ticks of a frame rate reading are counted over; the tick and draw times the
/// overlay shows are averaged over the same window.
const PERF_WINDOW: Duration = Duration::from_millis(500);

/// The figures of the [`PERF_WINDOW`] being counted: when it began, and the ticks and draws run
/// in it with the time they took. Until a window has published an average of the ticks (of the
/// draws), each sample is shown as it comes, so the first frames already have a reading.
#[derive(Debug, Clone, Copy, Default)]
struct PerfWindow {
    /// When the window began; `None` before the first ticks.
    start: Option<Duration>,
    ticks: u32,
    tick_us: u64,
    draws: u32,
    draw_us: u64,
    /// A window has published its tick average.
    ticks_published: bool,
    /// A window has published its draw average.
    draws_published: bool,
}

/// The number the frame generations of the next host start from: each host takes a range of its
/// own, 2^40 frames wide, so no two hosts of a process ever share a generation.
fn next_generation_base() -> u64 {
    static HOSTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    HOSTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) << 40
}

/// `duration` in whole microseconds, saturating.
fn duration_us(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// A wall-clock reading for the probe's cost in the overlay: the host build
/// has one; the browser's `Instant` panics, so there it reads nothing.
struct Stopwatch(#[cfg(not(target_arch = "wasm32"))] std::time::Instant);

impl Stopwatch {
    fn start() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        return Self(std::time::Instant::now());
        #[cfg(target_arch = "wasm32")]
        return Self();
    }

    fn elapsed_us(&self) -> Option<u64> {
        #[cfg(not(target_arch = "wasm32"))]
        return Some(duration_us(self.0.elapsed()));
        #[cfg(target_arch = "wasm32")]
        return None;
    }
}

/// What returning to the title (command 174) restores.
#[derive(Debug, Clone)]
struct GameStart {
    map_id: Option<u32>,
    at: (i32, i32),
    system_info: SystemInfo,
    /// The game's title, which a save's header must carry to be loaded.
    title: String,
    /// The title fields the title bar template names ([`LoadedGame::title_main`]).
    title_main: String,
    title_plus: String,
    /// The hero's sheet and its layout at boot, which the title shows again.
    player_texture: Option<Texture>,
    player_layout: SheetLayout,
}

/// What [`EngineHost::finish_boot`] takes of the loaded game.
struct Boot {
    map_id: Option<u32>,
    system_info: SystemInfo,
    tile_size: u32,
    databases: wolf_core::Databases,
    common_events: wolf_core::CommonEvents,
}

impl EngineHost {
    /// Places the player at `loaded.player_start` and aims the camera at it.
    pub fn new(loaded: LoadedGame) -> Self {
        let prep = EnginePrep::new(&loaded);
        Self::build(loaded, prep, Box::new(NullAudio))
    }

    /// [`Self::new`] and [`Self::from_prepared`]: the engine of `loaded` with the skin, fonts and
    /// shadows `prep` read.
    #[allow(
        clippy::too_many_lines,
        reason = "a flat struct literal, one line per field of the engine's state; the setup after it is in finish_boot"
    )]
    fn build(loaded: LoadedGame, prep: EnginePrep, audio: Box<dyn AudioEngine>) -> Self {
        let player = Player::new(loaded.player_start.0, loaded.player_start.1);
        let boot_player_texture = loaded.player_texture.clone();
        // Everything the game reads at run time goes through the guard, and below it through
        // the read-ahead cache (the guard checks warm bytes as it checks any).
        let boot_files = loaded.files.clone();
        let warm_files = loaded
            .files
            .map(|files| Arc::new(crate::WarmFiles::new(files)));
        let protection_guard = warm_files
            .clone()
            .map(|warm| Arc::new(ProtectionGuard::new(warm)));
        let files: Option<Arc<dyn GameFiles>> = protection_guard
            .clone()
            .map(|guard| -> Arc<dyn GameFiles> { guard });
        let mut host = Self {
            player,
            map: loaded.map,
            tileset: loaded.tileset,
            base_texture: loaded.base_texture,
            autotile_textures: loaded.autotile_textures,
            autotile_frame: 0,
            tick_count: 0,
            boot_veil: false,
            boot_veil_pictures: None,
            boot_veil_autorun: false,
            boot_loading_texture: loaded.loading_texture,
            play_time: PlayTime::new(),
            clock: None,
            player_texture: loaded.player_texture,
            leader_sprite: String::new(),
            leader_layout: loaded.player_layout,
            leader_waiting: false,
            follower_sprites: Default::default(),
            follower_layouts: Default::default(),
            follower_waiting: Default::default(),
            follower_textures: Default::default(),
            event_textures: loaded.event_textures,
            waiting_sheets: Vec::new(),
            missing_sprites: HashSet::new(),
            shadow_textures: prep.shadow_textures,
            camera: Camera2D::new(loaded.resolution_width, loaded.resolution_height),
            panorama_spec: None,
            panorama_texture: None,
            panorama_accum: (0.0, 0.0),
            panorama_number: PANORAMA_NONE,
            fog: FogLayer::new(),
            fog_texture: None,
            framebuffer: FrameBuffer::new(loaded.resolution_width, loaded.resolution_height),
            extend_aspect: None,
            extended_scene: None,
            extended_output: FrameBuffer::new(0, 0),
            input: InputSnapshot::default(),
            tile_size: loaded.tile_size,
            clear_color: Color::BLACK,
            events: {
                let mut runner = EventRunner::new();
                runner.step_unit = loaded.system_info.step_unit();
                runner
            },
            protection_guard,
            warm_files,
            files,
            pending_transfer: None,
            pending_follow_up: None,
            pending_placement: Placement::Checked,
            audio,
            mixer: AudioMixer::new(),
            speech: SpeechSlot::default(),
            picture_textures: HashMap::new(),
            mask_textures: HashMap::new(),
            screen_mask: None,
            bilinear_cache: RefCell::new(BilinearCache::default()),
            filtered_pictures: FilteredTextureCache::default(),
            text_cache: RefCell::new(TextPictureCache::new()),
            image_dimensions: Rc::new(RefCell::new(HashMap::new())),
            metrics_base_font_size: Rc::new(Cell::new(0)),
            entity_scratch: Vec::new(),
            owner_scratch: Vec::new(),
            attached_pictures: AttachedPictures::default(),
            retro_frames: (FrameBuffer::default(), FrameBuffer::default()),
            deferred_glyphs: Vec::new(),
            picture_budget: PictureBudget::default(),
            missing_pictures: HashSet::new(),
            videos: Videos::default(),
            window_skin: prep.window_skin,
            cursor_pulse: CursorPulse::default(),
            choice_fade: ChoiceFade::default(),
            continue_icon: ContinueIconState::default(),
            choice_center: loaded.system_info.choice_center(),
            picture_bilinear: loaded.system_info.picture_bilinear,
            legacy_choice_window: loaded.system_info.legacy_choice_window,
            // "Picture Behavior Ver 1": a v2.x game (its `Game.dat` settings stop short of byte
            // 35, which the Ver 2 stack needs) draws its negative pictures under the
            // characters.
            picture_order: if loaded.system_info.legacy_windows
                || loaded.system_info.short_settings
                || target_for(&loaded.title).negative_pictures_in_scene
            {
                PictureOrder::Legacy
            } else {
                PictureOrder::AfterScene
            },
            inline_images: InlineImages::new(),
            missing_images: HashSet::new(),
            skipped: Vec::new(),
            anomalies: AnomalyCounters::default(),
            faults: Vec::new(),
            trace_ring: None,
            developer_recording: None,
            error_log_path: None,
            warn: Box::new(warn_to_stderr),
            text_input_answer: None,
            interactive_text_input: false,
            text_entry: None,
            should_exit: false,
            halted_by: None,
            title_returns: 0,
            game_step_unit: loaded.system_info.step_unit(),
            frozen_frame: None,
            frozen_epoch: 0,
            #[cfg(feature = "gpu")]
            gpu: gpu_frame::GpuFrames::default(),
            boot_files,
            pending_restart: None,
            transition_images: HashMap::new(),
            fonts: Rc::new(RefCell::new(prep.fonts)),
            ui_scale: 1,
            presentation: FrameBuffer::new(0, 0),
            default_font_names: loaded.fonts.names.clone(),
            font_names: loaded.fonts.names,
            font_overrides: Default::default(),
            start: GameStart {
                map_id: loaded.map_id,
                at: loaded.player_start,
                system_info: loaded.system_info,
                title: loaded.title.clone(),
                title_main: loaded.title_main.clone(),
                title_plus: loaded.title_plus.clone(),
                player_texture: boot_player_texture,
                player_layout: loaded.player_layout,
            },
            game_fonts: prep.game_fonts,
            system_fonts: prep.system_fonts,
            hud: DiagnosticHud::new(),
            audio_levels: None,
            soundfont_name: None,
            perf: PerfStats::default(),
            phase_work: PhaseTimes::default(),
            stream: None,
            perf_window: PerfWindow::default(),
            target_fps: loaded.fps,
            frame_generation: next_generation_base(),
            audio_telemetry: None,
            tap_to_walk: true,
            frame_interpolation: true,
            subpixel_scrolling: true,
            camera_smoothing: CameraSmoothing::Off,
            motion: presentation::MotionState::default(),
            mouse_hold: 0,
            tap_interact: true,
            tap_interaction: None,
            tap_route: None,
            tap_dash_mode: TapDashMode::default(),
            tap_dashing: false,
            last_tap_walk: None,
            tap_ring: None,
            tap_assist: false,
            two_finger_cancel: true,
            long_press_ms: 500,
            swipe_step_mm: crate::pointer::SWIPE_STEP_MM,
            margin_taps: true,
            show_collision: false,
            show_event_ids: false,
            assist_pulse: (false, false),
            touch_navigation: false,
            swipe_queue: VecDeque::new(),
            swipe_gap: false,
            choice_touch_row: None,
            swipe_stall: 0,
            probe_taps: false,
            probe_log: ProbeLog::default(),
            probe_replay: None,
            replay_ticks_per_step: REPLAY_TICKS_PER_STEP,
            replay_sounds: Vec::new(),
            touch_map: TouchMap::None,
            failed_probe_root: None,
            drag: DragMode::Idle,
            drag_at: None,
            haptics: 0,
            mouse_was_down: false,
            event_was_running: false,
        };
        host.finish_boot(Boot {
            map_id: loaded.map_id,
            system_info: loaded.system_info,
            tile_size: loaded.tile_size,
            databases: loaded.databases,
            common_events: loaded.common_events,
        });
        host
    }

    /// What [`Self::build`] sets once the state stands: the system settings of the game
    /// (variables, compatibility, speeds, pictures, saves), the game folder, the databases
    /// and common events, the actors, the start map's music, background sound and panorama,
    /// and the camera.
    fn finish_boot(&mut self, boot: Boot) {
        self.events.map_id = boot.map_id.unwrap_or(UNKNOWN_MAP_ID);
        boot.system_info.apply(&mut self.events.world.variables);
        let folder = self
            .boot_files
            .as_ref()
            .map_or(crate::BASIC_DATA, |f| f.basic_folder());
        self.events.world.variables.basic_folder = folder.to_owned();
        boot.system_info
            .apply_window_defaults(&mut self.events.world.variables);
        self.sync_metrics_base_font_size();
        self.sync_date_time();
        self.events.hero_full_hitbox = boot.system_info.hero_full_hitbox;
        self.events.set_system_compat(&boot.system_info);
        self.rebase_tile_passability();
        self.events.tile_size = i32::try_from(boot.tile_size).unwrap_or(i32::MAX);
        self.events
            .set_character_settings(boot.system_info.character_settings);
        self.events.event_speed_table = boot.system_info.event_speed_table;
        self.player.speed_table = boot.system_info.hero_speed_table;
        self.player.tile_size = self.events.tile_size;
        self.player
            .set_pattern_count(boot.system_info.character_settings.pattern_count);
        self.events
            .world
            .pictures
            .set_legacy_move(boot.system_info.legacy_windows || boot.system_info.short_settings);
        self.events.world.zero_volume_is_full = boot.system_info.zero_volume_is_full;
        self.events.world.choice_ignores_key_input = !boot.system_info.choice_reads_key_input();
        self.events.world.basic_keys_follow_key_input =
            boot.system_info.basic_keys_follow_key_input();
        self.events.world.message_showing_is_sampled =
            boot.system_info.message_showing_is_sampled();
        self.events.world.frame_step = boot.system_info.frame_step;
        self.events.world.text_encoding = boot.system_info.text_encoding;
        self.events.world.saves = std::mem::take(&mut self.events.world.saves)
            .with_encoding(boot.system_info.text_encoding)
            .with_native_magic(boot.system_info.native_save_magic)
            .with_executable_magic(boot.system_info.executable_save_magic)
            .with_screen_width(boot.system_info.screen_width);
        // Until a host installs its own folder, event files and saves live in
        // memory, and `Data/...` reads (the version files packed in the
        // archives) come from the game's files.
        self.set_game_folder(Rc::new(MemoryGameFolder::new(self.files.clone())));
        self.events.world.databases = boot.databases;
        self.events.world.saves = std::mem::take(&mut self.events.world.saves)
            .with_bank_capacities(self.events.world.databases.bank_capacities());
        self.events.refresh_map_loop();
        self.watch_event_sheets();
        self.events.world.common_events = boot.common_events;
        self.events.world.metrics = Metrics::new(Rc::new(FileMetrics {
            files: self.files.clone(),
            fonts: Rc::clone(&self.fonts),
            base_font_size: Rc::clone(&self.metrics_base_font_size),
            text_scale: native_text_scale(self.framebuffer.width, self.framebuffer.height),
            image_sizes: Rc::clone(&self.image_dimensions),
            inline_sizes: RefCell::new(HashMap::new()),
            video_metas: RefCell::new(HashMap::new()),
            video_positions: Rc::clone(&self.videos.positions),
        }));
        self.events.reset_actors(&self.map.events);
        if let Some(map_id) = boot.map_id
            && let Some(bgm) = self.events.world.start_map_bgm(map_id)
        {
            self.mixer.play_bgm_now(self.audio.as_ref(), bgm);
        }
        if let Some(map_id) = boot.map_id {
            self.change_bgs(map_id);
            self.change_panorama(map_id);
        }
        self.update_camera();
        self.prefetch_scene();
    }

    /// Advances the simulation by one tick: autotile animation clock, map
    /// events or player movement (see [`EventRunner::tick`]), hero transfers,
    /// then camera.
    ///
    /// While the presses of a tap-select or a drag path are being made on a script screen
    /// ([`Self::is_probe_replaying`]) the call runs up to [`Self::replay_ticks_per_step`] ticks,
    /// so the cursor jumps to its item within a frame or two instead of walking there at the
    /// pace of the presses. The front end draws once, after the call. An `EASYWolf` host rule,
    /// not Game.exe behaviour; see `Self::tick_once` and [`REPLAY_TICKS_PER_STEP`].
    pub fn step(&mut self) {
        if self.halt_on_protected_data() {
            return;
        }
        let watch = Stopwatch::start();
        self.step_ticks();
        if let Some(spent) = watch.elapsed_us() {
            self.phase_work.vm_us = self.phase_work.vm_us.saturating_add(spent);
        }
    }

    /// The ticks of [`Self::step`].
    fn step_ticks(&mut self) {
        // For a crash report: the map the player is on.
        wolf_core::crash_context::set_active_map(self.events.map_id);
        self.tick_once();
        // The wheel's notches are the first tick's alone, as the frame's click is: a front end
        // that steps the same input again (fast-forward) must not turn them twice.
        self.input.mouse.wheel = 0;
        let mouse = self.input.mouse;
        let mut ticks = 1;
        while ticks < self.replay_ticks_per_step
            && self.probe_replay.is_some()
            && self.pending_transfer.is_none()
            && self.pending_restart.is_none()
            && !self.should_exit
        {
            // The frame's click is the first tick's alone: a game reading the pointer sees no
            // button held for a whole batch.
            self.input.mouse = MouseState {
                left: false,
                right: false,
                middle: false,
                ..mouse
            };
            self.tick_once();
            ticks += 1;
        }
        self.input.mouse = mouse;
        if let Some(arguments) = self.pending_restart.take() {
            self.restart_with_arguments(&arguments);
        }
    }

    /// Stops the game when it read protected data that is not a font ([`ProtectionGuard`]): the
    /// engine never plays on without such a file. True once the game is halted.
    fn halt_on_protected_data(&mut self) -> bool {
        let tripped = self
            .protection_guard
            .as_ref()
            .is_some_and(|guard| guard.tripped());
        if tripped && self.halted_by.is_none() {
            log::error!("{}", Refusal::Protected);
            self.halted_by = Some(Refusal::Protected);
            self.should_exit = true;
        }
        self.halted_by.is_some()
    }

    /// Keeps [`Self::boot_veil`]: on for the tick of a load on the first tick, then until the fade
    /// has ended and the game has put up its own screen, at most [`BOOT_VEIL_MAX_TICKS`] ticks in.
    ///
    /// An autorun event still running on the first tick over an empty picture list (a title built
    /// by the map's own autorun) also raises it, and lowers it as soon as the game shows a
    /// picture, opens a message, choice or input box, transfers, or the autorun ends.
    fn update_boot_veil(&mut self, boot_load: bool, transferred: bool) {
        let ui_open = self.events.shown_message().is_some()
            || self.events.interpreter.choices().is_some()
            || self.text_entry.is_some();
        if boot_load {
            self.boot_veil = true;
            self.boot_veil_autorun = false;
            self.boot_veil_pictures = None;
            return;
        }
        if self.tick_count == 1
            && !transferred
            && self.events.is_busy()
            && self.events.world.pictures.is_empty()
            && !ui_open
        {
            self.boot_veil = true;
            self.boot_veil_autorun = true;
            self.boot_veil_pictures = None;
        }
        if !self.boot_veil {
            return;
        }
        let pictures = self.events.world.pictures.len();
        let settled = *self.boot_veil_pictures.get_or_insert(pictures);
        let ended = !self.events.world.screen_transition.is_running();
        let autorun_done =
            self.boot_veil_autorun && (ui_open || transferred || !self.events.is_busy());
        if self.tick_count > BOOT_VEIL_MAX_TICKS || (ended && (pictures > settled || autorun_done))
        {
            self.boot_veil = false;
            self.boot_veil_autorun = false;
        }
    }

    /// Copies system variable 8 to the picture metrics, which measure text at that size.
    fn sync_metrics_base_font_size(&self) {
        let size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        self.metrics_base_font_size.set(size);
    }

    /// One tick of the simulation, the same function whether it is the only one of a
    /// [`Self::step`] or one of a batch of a fast replay: every part of the host the game can
    /// observe runs in it (the text variables, transfers, the audio requests, the fonts and
    /// textures), and only the drawing is left to the front end.
    ///
    /// While a replay is under way ([`Self::probe_replay`]) and batched
    /// ([`Self::replay_ticks_per_step`] over 1), a sound effect already played since the replay
    /// began is not played again: the cursor moving along the rows gives one sound, not one per
    /// press, though the replay goes on over several frames. Another effect plays once. The
    /// cursor sound is not named anywhere: it is the effect the presses repeat.
    fn tick_once(&mut self) {
        // A transfer waits for its map: nothing runs, the screen stays as the
        // transition left it.
        if self.pending_transfer.is_some() {
            self.motion.hold();
            return;
        }
        self.begin_motion_tick();
        let replaying = self.probe_replay.is_some() && self.replay_ticks_per_step > 1;
        if let Some((ring, _)) = &self.trace_ring {
            ring.borrow_mut().set_tick(self.tick_count);
        }
        self.record_developer_tick();
        self.advance_clocks();
        let (input, swipe) = self.tick_input();
        self.update_tap_to_walk(&input);
        self.events.set_walk_key(self.tap_walk_step_key());
        self.events.world.choice_hit = self.choice_hit_layout();
        let world = MapCollision::new(&self.map, &self.tileset);
        self.sync_metrics_base_font_size();
        let signal = self
            .events
            .tick(&mut self.player, &input, &self.map.events, &world);
        self.sync_metrics_base_font_size();
        self.sync_font_slots();
        self.sync_tile_passability();
        // A load on the first tick is a game restoring its settings (or a suspended game) before
        // its title.
        let boot_load =
            self.tick_count == 1 && matches!(signal, Some(InterpreterSignal::GameLoaded { .. }));
        let transferred = matches!(signal, Some(InterpreterSignal::MapTransfer { .. }));
        self.update_boot_veil(boot_load, transferred);
        if let Some(signal) = signal {
            self.handle_signal(signal);
            self.sync_metrics_base_font_size();
            self.sync_font_slots();
        }
        self.advance_probe_replay(swipe.is_some());
        self.advance_touch_map();
        self.drive_drag_select();
        self.apply_map_chip_overwrites();
        self.apply_tileset_request();
        self.answer_text_input();
        self.play_tick_sounds(replaying);
        self.capture_frozen_frame();
        self.load_transition_image();
        self.load_leader_sprite();
        self.load_follower_sprites();
        self.load_event_sheets();
        self.prewarm_gpu_sheets();
        for command in self.events.take_unsupported() {
            let message = format!("skipped {}", self.describe(&command));
            self.record_fault(FaultCategory::SkippedOpcode, message);
            self.skipped.push(command);
        }
        let anomalies = self.events.take_anomalies();
        self.anomalies.merge(&anomalies);
        for message in self.audio.take_errors() {
            self.record_fault(FaultCategory::MissingAudio, message);
        }
        self.step_videos();
        self.load_picture_textures();
        self.load_shown_images();
        // The choice window's update runs every frame (from the
        // main loop), shown or not, then the message window's.
        self.cursor_pulse.step(self.window_skin.cursor_frames);
        let show_window = self.system_var(SYSTEM_SHOW_CHOICE_WINDOW);
        let choosing = self.events.shown_choices().is_some();
        self.choice_fade.step(choosing, show_window);
        self.continue_icon.step(self.window_skin.pause_frames);
        self.update_camera();
        self.end_motion_tick();
    }

    /// The clocks of a tick: the text and date variables, the tick count, the play time, the
    /// autotile frame, the panorama's scroll and the fog.
    fn advance_clocks(&mut self) {
        self.sync_text_variables();
        self.sync_date_time();
        self.tick_count = self.tick_count.wrapping_add(1);
        let now = self.clock.as_deref().map(MonotonicClock::now_ms);
        self.play_time.tick(now, &mut self.events.world.variables);
        // Keeping the low 32 bits is harmless: the renderer wraps the frame
        // at each image's frame count.
        #[allow(clippy::cast_possible_truncation)]
        let frame = (self.tick_count / u64::from(TICKS_PER_AUTOTILE_FRAME)) as u32;
        self.autotile_frame = frame;
        self.update_panorama();
        if let Some(spec) = &self.panorama_spec {
            self.panorama_accum.0 += spec.speed_x as f32 / PANORAMA_SPEED_UNITS;
            self.panorama_accum.1 += spec.speed_y as f32 / PANORAMA_SPEED_UNITS;
        }
        self.update_fog();
    }

    /// The input the game sees this tick, and the swipe press it holds. The input box takes
    /// the keys while it is open; the mouse still reaches the game (a click on its own OK
    /// button answers through command 125). The presses the tap assist made count once, and a
    /// tap walk that runs holds Sub (`Self::tap_walk_holds_sub`).
    fn tick_input(&mut self) -> (InputSnapshot, Option<Swipe>) {
        let mut input = if self.text_entry.is_some() {
            InputSnapshot {
                mouse: self.input.mouse,
                ..InputSnapshot::default()
            }
        } else {
            self.input
        };
        let (confirm, cancel) = std::mem::take(&mut self.assist_pulse);
        input.action |= confirm;
        input.cancel |= cancel;
        let swipe = self.next_swipe_press();
        match swipe {
            Some(Swipe::Up) => input.up = true,
            Some(Swipe::Down) => input.down = true,
            Some(Swipe::Left) => input.left = true,
            Some(Swipe::Right) => input.right = true,
            None => {}
        }
        if input.up || input.down || input.left || input.right || input.action || input.cancel {
            self.failed_probe_root = None;
        }
        input.sub |= self.tap_walk_holds_sub(&input);
        (input, swipe)
    }

    /// What the host does for the interpreter's `signal`: a hero transfer, a loaded game, a
    /// return to the title, the end of the game.
    fn handle_signal(&mut self, signal: InterpreterSignal) {
        match signal {
            // The interpreter started the transfer's transition;
            // the frame shown before the move is copied below.
            InterpreterSignal::MapTransfer {
                target: TRANSFER_TARGET_HERO,
                map_id,
                x,
                y,
                direction,
                ..
            } => {
                let at = HalfPoint { x, y };
                if let Err(error) = self.start_transfer(map_id, at, Placement::Runtime) {
                    self.record_fault(
                        FaultCategory::ScriptError,
                        format!("map transfer skipped: {error:?}"),
                    );
                }
                if let Some(facing) = direction.and_then(Direction::from_numpad) {
                    self.player.facing = facing;
                }
            }
            // Command 220 loaded a save: the hero goes where it was saved.
            // The map is built from its file: the saved tiles, size included,
            // replace the file's, then the map's actors are
            // placed: the saved ones are put back.
            InterpreterSignal::GameLoaded {
                map_id,
                x,
                y,
                direction,
                events,
                tiles,
                hero_opacity,
                hero_move_speed,
                hero_half_tile,
                followers,
                hero_height,
                masked_characters,
                panorama,
            } => {
                self.transfer_waiting(
                    map_id,
                    hero_half_tile.unwrap_or_else(|| HalfPoint::of_tile(x, y)),
                    FollowUp::LoadedGame {
                        events,
                        tiles,
                        direction,
                        hero_opacity,
                        hero_move_speed,
                        hero_height,
                        followers,
                        masked_characters,
                        panorama,
                    },
                );
            }
            // Command 174: back to the title.
            InterpreterSignal::ReturnToTitle => {
                self.return_to_title();
                self.record_reset(RESET_BY_TITLE_COMMAND);
            }
            // Command 1000 [6]: the game starts again, after this tick.
            InterpreterSignal::RestartGame { arguments } => {
                self.pending_restart = Some(arguments);
            }
            // Command 175: Game.exe sets its termination flag.
            InterpreterSignal::ExitGame => self.should_exit = true,
            _ => {}
        }
    }

    /// The tick's sound effects (in a batched replay, an effect already played since the
    /// replay began is not played again), the audio requests, then the sound object's frame.
    fn play_tick_sounds(&mut self, replaying: bool) {
        for sound in self.events.take_sounds() {
            if replaying {
                if self.replay_sounds.contains(&sound) {
                    continue;
                }
                self.replay_sounds.push(sound.clone());
            }
            self.mixer.play_sound(sound);
        }
        for request in std::mem::take(&mut self.events.world.audio_requests) {
            self.mixer.request(self.audio.as_ref(), request);
        }
        // The sound object's frame, after the events.
        self.mixer.tick(self.audio.as_ref());
    }

    /// Installs `audio` and starts the current map's music on it.
    pub fn set_audio(&mut self, audio: Box<dyn AudioEngine>) {
        self.videos.silence(self.audio.as_ref());
        self.audio = audio;
        if let Some(bgm) = self.mixer.bgm() {
            self.audio.play_bgm(bgm);
        }
    }

    /// Gives the play time (system variables 28 to 31) the host's monotonic clock and starts
    /// counting from now. Without a clock, variables 29 to 31 stay as they are.
    pub fn set_clock(&mut self, clock: Rc<dyn MonotonicClock>) {
        self.play_time.start(clock.now_ms());
        self.clock = Some(clock);
    }

    /// Sets system variables 77 to 82 (year, month, day, hour, minute, second) to the clock's
    /// reading; events cannot write them, so a game's `Sys[77] == 0` guard never holds.
    fn sync_date_time(&mut self) {
        let system = &mut self.events.world.variables.system;
        for (n, value) in SYSTEM_DATE_TIME.zip(current_date_time()) {
            system.insert(n, value);
        }
    }

    /// Sets system variable 111 "Window Active?", which events cannot write.
    ///
    /// The play time (variables 28 to 31) does not count while the window is not active, the
    /// app being paused or in the background: a deliberate deviation, see [`PlayTime`].
    pub fn set_window_active(&mut self, active: bool) {
        let now = self.clock.as_deref().map(MonotonicClock::now_ms);
        self.play_time.set_active(active, now);
        self.events
            .world
            .variables
            .system
            .insert(SYSTEM_WINDOW_ACTIVE, i32::from(active));
    }

    /// The language of the machine's system, which names the pad buttons of system strings
    /// 4..=6. Japanese until a front end sets it.
    pub fn set_system_language(&mut self, language: wolf_core::SystemLanguage) {
        self.events.world.variables.system_language = language;
    }
}
