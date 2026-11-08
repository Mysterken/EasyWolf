//! Platform-independent game runner: simulation tick and frame rendering,
//! over a [`GameFiles`] `Data` folder.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use wolf_core::actor::{ROUTE_SKIP, route};
use wolf_core::event::UNKNOWN_MAP_ID;
use wolf_core::follower::FOLLOWER_COUNT;
use wolf_core::interpreter::TRANSFER_TARGET_HERO;
use wolf_core::map_edit::TileGrid;
use wolf_core::picture::{Metrics, Picture, PictureMetrics, PictureSource};
use wolf_core::play_time::{MonotonicClock, PlayTime};
use wolf_core::system_info::{
    FontMode, SYSTEM_ALLOW_MOUSE_ON_WINDOWS, SYSTEM_BASE_FONT_SIZE, SYSTEM_CHOICE_MARGIN_X,
    SYSTEM_CHOICE_MARGIN_Y, SYSTEM_CHOICE_SEPARATION, SYSTEM_CHOICE_WINDOW_X,
    SYSTEM_CHOICE_WINDOW_Y, SYSTEM_CONTINUE_ICON_X, SYSTEM_CONTINUE_ICON_Y, SYSTEM_FONT_THICKNESS,
    SYSTEM_LINE_SPACING, SYSTEM_MESSAGE_WINDOW_X, SYSTEM_MESSAGE_WINDOW_Y,
    SYSTEM_SHOW_CHOICE_WINDOW, SYSTEM_TILE_SIZE,
};
use wolf_core::system_info::{SYSTEM_STRING_TITLE_BAR, SYSTEM_TOUCH_TO_MOUSE, title_bar};
use wolf_core::{
    AudioEngine, AudioMixer, AudioRequest, BgmChange, CollisionWorld, Direction, EventRunner,
    ExpandedText, FOG_SCREEN_DARKENING, FogBlend, FogLayer, FogLoad, HalfPoint, InlineImage,
    InputSnapshot, InterpreterSignal, MapCollision, MapPanoramaSpec, MouseState, NullAudio, Player,
    RESET_BY_F12, RESET_BY_TITLE_COMMAND, SYSTEM_FOG_BLEND, SYSTEM_FOG_OPACITY,
    SYSTEM_RESET_HISTORY, SYSTEM_WINDOW_ACTIVE, SaveFiles, Saves, ScreenCapture, StepUnit,
    StringHost, StringServices, SystemInfo, TRIGGER_ACTION_KEY, TextInputAnswer, TextSpan,
    UnsupportedCommand, fog_alpha, map_panorama,
};
use wolf_core::{ChoiceHitLayout, ChoiceHitSettings};
use wolf_parsers::{MovementRoute, RouteCommand, WolfMap, WolfTileSet};
use wolf_render::debug_overlay;
use wolf_render::{
    AudioLevels, AudioStatus, AudioTelemetry, Camera2D, ChoiceFade, ChoiceLayout, ChoiceLook,
    ChoicePlacement, Color, ContinueIconPlacement, ContinueIconState, ContinueLook, CursorLook,
    CursorPulse, DiagnosticHud, FONT_SLOTS, Fog, FontEngine, FrameBuffer, HudView, InlineImages,
    MessageOrigin, OverlayCanvas, Panorama, PerfStats, PictureLayer, PictureOrder, PictureSlot,
    PictureStack, RenderEntity, Scene, SceneInsets, Shadow, SheetLayout, StreamProgress, TapRing,
    Texture, TileMapView, WindowSkin, WindowStyle, apply_rule_transition, apply_screen_flash,
    apply_screen_tone, apply_transition, event_entities_indexed_at, message_window_rect,
    render_choices_colored, render_message, render_scene_stacked, render_scene_with,
    render_text_entry,
};

use crate::assets::{
    AssetLoader, LoadedGame, MapAssets, event_sheet_paths, load_event_texture, load_inline_image,
    load_picture_texture, load_shadow_textures, load_textures, load_window_skin,
};
use crate::files::{GameFiles, MemoryGameFolder, data_path};
use crate::fonts::{FontFace, FontLibrary, assign_fonts, game_font_library, primary_face};
use crate::pointer::{PointerInput, Swipe, Tap};
use crate::probe::{
    Explored, Explorer, ProbeBudget, ProbeFailure, ProbeLog, ProbeReplay, ProbeResult,
    probe_tap_path, waits_for_basic_keys,
};
use crate::target::target_for;
use crate::text_entry::{EntryKey, TextEntry};
use crate::texture_cache::PictureBudget;
use crate::touch_map::{DragMode, ScreenSignature, TouchMap};

#[cfg(feature = "mem-stats")]
mod mem_report;

/// Simulation ticks each autotile animation frame is shown for.
pub const TICKS_PER_AUTOTILE_FRAME: u32 = 16;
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
    MissingPicture,
    MissingSprite,
    MissingImage,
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
    pub map_id: u32,
    /// The hero's tile.
    pub tile: (i32, i32),
    pub category: FaultCategory,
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

/// `seconds` since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ` (UTC).
fn utc_timestamp(seconds: u64) -> String {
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
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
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

/// Why a map transfer was not carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    /// The game runs on synthetic assets, with no maps to load.
    NoDataDirectory,
    /// Map `map_id` could not be resolved, read or parsed.
    MapNotFound { map_id: u32 },
    /// `(x, y)` lies outside the destination map.
    OutOfBounds { map_id: u32, x: i32, y: i32 },
    /// Map `map_id` is in a streamed game's archive and has not been fetched
    /// yet ([`GameFiles::is_pending`]).
    PendingHydration { map_id: u32 },
}

/// A hero transfer waiting for its map to be fetched. The game holds still
/// ([`EngineHost::step`] does nothing) until [`EngineHost::resume_pending_transfer`]
/// carries it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingTransfer {
    pub target_map_id: u32,
    /// Where the hero lands, in half tiles.
    pub at: HalfPoint,
}

/// What follows a hero transfer that command 220 or 174 made, once the hero is
/// on the other map (or the transfer was skipped).
#[derive(Debug)]
enum FollowUp {
    /// Command 220 loaded a save: its tiles and actors replace the map's, and
    /// the hero faces `direction` (a numpad digit) with the opacity the save held (`None`: an
    /// engine save, which leaves it).
    LoadedGame {
        events: Vec<wolf_core::SavedEvent>,
        tiles: Option<wolf_core::MapTiles>,
        direction: u8,
        hero_opacity: Option<u8>,
    },
    /// Command 174: the start map is on screen as a new game's.
    ReturnToTitle,
}

/// Picture sizes for command 124: images read from the game's `Data`
/// folder (once each), text laid out as the renderer draws it.
struct FileMetrics {
    files: Option<Rc<dyn GameFiles>>,
    fonts: Rc<RefCell<FontEngine>>,
    image_sizes: RefCell<HashMap<String, Option<(u32, u32)>>>,
    inline_sizes: RefCell<HashMap<InlineImage, Option<(u32, u32)>>>,
}

impl FileMetrics {
    /// The size of an icon's or inline image's file, read once.
    fn inline_size(&self, image: &InlineImage) -> Option<(u32, u32)> {
        if let Some(&size) = self.inline_sizes.borrow().get(image) {
            return size;
        }
        let size = self
            .files
            .as_deref()
            .and_then(|files| load_inline_image(files, image))
            .map(|texture| (texture.width, texture.height));
        self.inline_sizes.borrow_mut().insert(image.clone(), size);
        size
    }
}

impl PictureMetrics for FileMetrics {
    fn image_size(&self, file: &str) -> Option<(u32, u32)> {
        if let Some(&size) = self.image_sizes.borrow().get(file) {
            return size;
        }
        let size = self
            .files
            .as_deref()
            .and_then(|files| load_picture_texture(files, file))
            .map(|texture| (texture.width, texture.height));
        self.image_sizes.borrow_mut().insert(file.to_owned(), size);
        size
    }

    fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
        let fonts = self.fonts.borrow();
        wolf_render::picture::text_size(&fonts, text, |image| self.inline_size(image))
    }
}

/// The file `picture` is drawn from, none for the names of windows
/// Game.exe draws itself.
/// Whether tile coordinate `pos` is on a map `len` tiles across. An
/// event-only controller map has no tiles (`len` 0) and only the origin to
/// put the hero on.
fn tile_inside(pos: i32, len: u32) -> bool {
    if len == 0 {
        pos == 0
    } else {
        u32::try_from(pos).is_ok_and(|pos| pos < len)
    }
}

/// Whether `file` is a movie, which the engine does not play: a picture that
/// names one is drawn as nothing.
fn is_video_file(file: &str) -> bool {
    let Some((_, extension)) = file.rsplit_once('.') else {
        return false;
    };
    ["ogv", "mp4", "avi", "wmv"]
        .iter()
        .any(|video| extension.eq_ignore_ascii_case(video))
}

fn drawn_by_file(picture: &Picture) -> Option<&str> {
    match &picture.source {
        PictureSource::Window { file, .. } if wolf_render::picture::shape(file).is_some() => None,
        source => source.file(),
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
    pub player: Player,
    pub map: WolfMap,
    pub tileset: WolfTileSet,
    pub base_texture: Texture,
    /// Autotile images by autotile number - 1.
    pub autotile_textures: Vec<Option<Texture>>,
    /// Animation frame drawn for every autotile: advances once every
    /// [`TICKS_PER_AUTOTILE_FRAME`] ticks of [`EngineHost::tick_count`].
    pub autotile_frame: u32,
    /// Simulation ticks run by [`EngineHost::step`], wrapping on overflow.
    pub tick_count: u64,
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
    pub camera: Camera2D,
    /// The map's panorama (遠景画像) and its image, drawn beneath the
    /// tilemap; a map may keep the previous one.
    pub panorama_spec: Option<MapPanoramaSpec>,
    pub panorama_texture: Option<Texture>,
    /// The panorama's auto-scroll so far, in pixels.
    pub panorama_accum: (f32, f32),
    /// The fog layer (system variables 61 to 65): its scroll state and its
    /// image, drawn over the whole map scene. Not part of a save: the
    /// variables are, and the fog loads again from variable 61.
    pub fog: FogLayer,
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
    pub tile_size: u32,
    pub clear_color: Color,
    /// Map events started by the player, and the one running.
    pub events: EventRunner,
    /// The `Data` folder maps and images are loaded from as the game runs;
    /// `None` for a synthetic game.
    pub files: Option<Rc<dyn GameFiles>>,
    /// A hero transfer waiting for its map to be fetched.
    pending_transfer: Option<PendingTransfer>,
    /// What to do once the pending transfer is carried out or given up on.
    pending_follow_up: Option<FollowUp>,
    /// Plays sound effects and music; silent ([`NullAudio`]) until a host
    /// installs a backend with [`EngineHost::set_audio`].
    pub audio: Box<dyn AudioEngine>,
    /// Times music fades, background sounds and delayed sound effects
    /// (command 140, map music) for [`Self::audio`].
    pub mixer: AudioMixer,
    /// Images of the pictures shown so far, by file name.
    pub picture_textures: HashMap<String, Texture>,
    /// How many bytes of [`Self::picture_textures`] are kept, and which are dropped first.
    picture_budget: PictureBudget,
    /// Picture files that failed to load, so they are tried once.
    missing_pictures: HashSet<String>,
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
    /// Every defect met so far, in the order recorded
    /// ([`Self::record_fault`]).
    pub faults: Vec<EngineFault>,
    /// When set, each fault is also appended to this file as a line of text.
    pub error_log_path: Option<PathBuf>,
    /// Receives the warnings; stderr until [`Self::set_warning_sink`].
    warn: WarningSink,
    /// The frame shown when command 161 froze the screen: shown
    /// while frozen, then laid over the scene while command 162 fades it.
    frozen_frame: Option<FrameBuffer>,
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
    /// Where and on which map a new game begins, and the system variables
    /// it starts with, for command 174.
    start: GameStart,
    /// The fonts of the game's `Data` folder, and the host's once a front
    /// end asks for them ([`Self::use_system_fonts`]).
    game_fonts: FontLibrary,
    system_fonts: Option<FontLibrary>,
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
    /// How far a streamed game's background download has got, for the
    /// overlay ([`Self::set_stream_progress`]).
    stream: Option<StreamProgress>,
    /// Where the current frame-rate window began and the ticks run since.
    perf_window: Option<(Duration, u32)>,
    /// Where the current presented-frame window began and the frames shown since, while a front
    /// end draws more frames than the game has ticks ([`Self::record_frame_presented`]).
    present_window: Option<(Duration, u32)>,
    /// The frames per second shown on the overlay in place of the tick rate, while the front end
    /// presents between ticks; `None` when it does not.
    presented_fps: Option<f32>,
    /// When the last frame was presented, on the clock of [`Self::record_ticks`].
    last_presented: Duration,
    /// Counts the frames [`Self::render`] has produced, and the changes of the shown frame: a front
    /// end that has uploaded the frame of generation `n` need not upload it again. It starts
    /// from a number of its own for each host ([`next_generation_base`]), so that a front end
    /// that goes from one game to the next never mistakes the frame of the new one for the frame
    /// it uploaded of the old.
    frame_generation: u64,
    /// The fraction of a tick, in `0.0..=1.0`, the moving things are drawn past the last tick
    /// ([`Self::set_render_alpha`]).
    render_alpha: f32,
    /// What the output stream reports of its timing, for the overlay and the panel
    /// ([`Self::set_audio_telemetry`]).
    audio_telemetry: Option<AudioTelemetry>,
    /// Whether a click or tap on the map walks the hero to that tile (an
    /// engine feature: Game.exe has no such input). On by default, and
    /// idle while a game reads the mouse itself ([`MOUSE_OWNERSHIP_TICKS`]).
    pub tap_to_walk: bool,
    /// Ticks left in which a game that read the mouse still owns the clicks; reset to
    /// [`MOUSE_OWNERSHIP_TICKS`] by each tick that reads it.
    mouse_hold: u32,
    /// Whether a tap that starts a walk ([`Self::tap_to_walk`]) on a map event the action key can
    /// start walks to it and talks to it; see [`Self::start_tap_to_walk`]. An `EASYWolf` host
    /// option, not Game.exe behaviour. On by default. Not persisted yet: the player settings
    /// (P4) will make it a saved setting.
    pub tap_interact: bool,
    /// The event the tap walk in progress is going to talk to.
    tap_interaction: Option<TapInteraction>,
    /// The route [`Self::start_tap_to_walk`] gave the hero, while the hero
    /// is on it. The hero has one forced-route slot, so a route an event
    /// gives it meanwhile takes the slot; this copy tells the two apart.
    tap_route: Option<MovementRoute>,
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
    /// player settings (P4) will make it a saved setting.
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
    /// navigation). Default off in the engine and on the desktop front end, on
    /// in the Android and web front ends, which set it. Not persisted: the
    /// player settings (P4) will make it a saved setting.
    pub probe_taps: bool,
    /// What the probes did, for the tests and the measurement example.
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

/// How long the ticks of a frame rate reading are counted over.
const PERF_WINDOW: Duration = Duration::from_millis(500);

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
}

impl EngineHost {
    /// Places the player at `loaded.player_start` and aims the camera at it.
    pub fn new(loaded: LoadedGame) -> Self {
        let player = Player::new(loaded.player_start.0, loaded.player_start.1);
        let mut host = Self {
            player,
            map: loaded.map,
            tileset: loaded.tileset,
            base_texture: loaded.base_texture,
            autotile_textures: loaded.autotile_textures,
            autotile_frame: 0,
            tick_count: 0,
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
            shadow_textures: Vec::new(),
            camera: Camera2D::new(loaded.resolution_width, loaded.resolution_height),
            panorama_spec: None,
            panorama_texture: None,
            panorama_accum: (0.0, 0.0),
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
            files: loaded.files,
            pending_transfer: None,
            pending_follow_up: None,
            audio: Box::new(NullAudio),
            mixer: AudioMixer::new(),
            picture_textures: HashMap::new(),
            picture_budget: PictureBudget::default(),
            missing_pictures: HashSet::new(),
            window_skin: WindowSkin::default(),
            cursor_pulse: CursorPulse::default(),
            choice_fade: ChoiceFade::default(),
            continue_icon: ContinueIconState::default(),
            choice_center: loaded.system_info.choice_center(),
            legacy_choice_window: loaded.system_info.legacy_choice_window,
            picture_order: if loaded.system_info.legacy_windows
                || target_for(&loaded.title).negative_pictures_in_scene
            {
                PictureOrder::Legacy
            } else {
                PictureOrder::AfterScene
            },
            inline_images: InlineImages::new(),
            missing_images: HashSet::new(),
            skipped: Vec::new(),
            faults: Vec::new(),
            error_log_path: None,
            warn: Box::new(warn_to_stderr),
            text_input_answer: None,
            interactive_text_input: false,
            text_entry: None,
            should_exit: false,
            title_returns: 0,
            game_step_unit: loaded.system_info.step_unit(),
            frozen_frame: None,
            transition_images: HashMap::new(),
            fonts: Rc::new(RefCell::new({
                let mut fonts = FontEngine::new().with_base_size(loaded.fonts.base_size);
                fonts.set_font_mode(loaded.system_info.font_mode);
                fonts.set_line_spacing(loaded.system_info.line_spacing);
                fonts
            })),
            ui_scale: 1,
            presentation: FrameBuffer::new(0, 0),
            font_names: loaded.fonts.names,
            start: GameStart {
                map_id: loaded.map_id,
                at: loaded.player_start,
                system_info: loaded.system_info,
                title: loaded.title.clone(),
                title_main: loaded.title_main.clone(),
                title_plus: loaded.title_plus.clone(),
            },
            game_fonts: FontLibrary::new(),
            system_fonts: None,
            hud: DiagnosticHud::new(),
            audio_levels: None,
            soundfont_name: None,
            perf: PerfStats::default(),
            stream: None,
            perf_window: None,
            present_window: None,
            presented_fps: None,
            last_presented: Duration::ZERO,
            frame_generation: next_generation_base(),
            render_alpha: 0.0,
            audio_telemetry: None,
            tap_to_walk: true,
            mouse_hold: 0,
            tap_interact: true,
            tap_interaction: None,
            tap_route: None,
            tap_ring: None,
            tap_assist: false,
            two_finger_cancel: true,
            long_press_ms: 500,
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
        host.events.map_id = loaded.map_id.unwrap_or(UNKNOWN_MAP_ID);
        loaded.system_info.apply(&mut host.events.world.variables);
        loaded
            .system_info
            .apply_window_defaults(&mut host.events.world.variables);
        host.events.hero_full_hitbox = loaded.system_info.hero_full_hitbox;
        host.events.adjusted_version = loaded.system_info.adjusted_version;
        host.events.tile_size = i32::try_from(loaded.tile_size).unwrap_or(i32::MAX);
        host.events.character_settings = loaded.system_info.character_settings;
        host.events.event_speed_table = loaded.system_info.event_speed_table;
        host.player.speed_table = loaded.system_info.hero_speed_table;
        host.player.tile_size = host.events.tile_size;
        host.events.world.zero_volume_is_full = loaded.system_info.zero_volume_is_full;
        host.events.world.choice_ignores_key_input = !loaded.system_info.choice_reads_key_input();
        host.events.world.frame_step = loaded.system_info.frame_step;
        host.events.world.text_encoding = loaded.system_info.text_encoding;
        host.events.world.saves = std::mem::take(&mut host.events.world.saves)
            .with_encoding(loaded.system_info.text_encoding)
            .with_native_magic(loaded.system_info.native_save_magic);
        // Until a host installs its own folder, event files and saves live in
        // memory, and `Data/...` reads (the version files packed in the
        // archives) come from the game's files.
        host.set_game_folder(Rc::new(MemoryGameFolder::new(host.files.clone())));
        host.events.world.databases = loaded.databases;
        host.events.refresh_map_loop();
        host.watch_event_sheets();
        host.events.world.common_events = loaded.common_events;
        host.events.world.metrics = Metrics::new(Rc::new(FileMetrics {
            files: host.files.clone(),
            fonts: Rc::clone(&host.fonts),
            image_sizes: RefCell::new(HashMap::new()),
            inline_sizes: RefCell::new(HashMap::new()),
        }));
        if let Some(files) = host.files.as_deref() {
            host.window_skin = load_window_skin(files, &host.events.world.databases);
            host.fonts
                .borrow_mut()
                .set_palette(host.window_skin.text_colors.clone());
            host.game_fonts = game_font_library(files);
            host.assign_fonts();
        }
        if loaded.system_info.shadows
            && let Some(files) = host.files.as_deref()
        {
            host.shadow_textures = load_shadow_textures(files, &host.events.world.databases);
        }
        host.events.reset_actors(&host.map.events);
        if let Some(map_id) = loaded.map_id
            && let Some(bgm) = host.events.world.start_map_bgm(map_id)
        {
            host.mixer.play_bgm_now(host.audio.as_ref(), bgm);
        }
        if let Some(map_id) = loaded.map_id {
            host.change_panorama(map_id);
        }
        host.update_camera();
        host
    }

    /// Advances the simulation by one tick: autotile animation clock, map
    /// events or player movement (see [`EventRunner::tick`]), hero transfers,
    /// then camera.
    ///
    /// While the presses of a tap-select or a drag path are being made on a script screen
    /// ([`Self::is_probe_replaying`]) the call runs up to [`Self::replay_ticks_per_step`] ticks,
    /// so the cursor jumps to its item within a frame or two instead of walking there at the
    /// pace of the presses. The front end draws once, after the call. An `EASYWolf` host rule,
    /// not Game.exe behaviour; see [`Self::tick_once`] and [`REPLAY_TICKS_PER_STEP`].
    pub fn step(&mut self) {
        self.tick_once();
        // The wheel's notches are the first tick's alone, as the frame's click is: a front end
        // that steps the same input again (fast-forward) must not turn them twice.
        self.input.mouse.wheel = 0;
        let mouse = self.input.mouse;
        let mut ticks = 1;
        while ticks < self.replay_ticks_per_step
            && self.probe_replay.is_some()
            && self.pending_transfer.is_none()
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
            return;
        }
        let replaying = self.probe_replay.is_some() && self.replay_ticks_per_step > 1;
        self.sync_text_variables();
        self.tick_count = self.tick_count.wrapping_add(1);
        let now = self.clock.as_deref().map(MonotonicClock::now_ms);
        self.play_time.tick(now, &mut self.events.world.variables);
        // Keeping the low 32 bits is harmless: the renderer wraps the frame
        // at each image's frame count.
        #[allow(clippy::cast_possible_truncation)]
        let frame = (self.tick_count / u64::from(TICKS_PER_AUTOTILE_FRAME)) as u32;
        self.autotile_frame = frame;
        if let Some(spec) = &self.panorama_spec {
            self.panorama_accum.0 += spec.speed_x as f32 / PANORAMA_SPEED_UNITS;
            self.panorama_accum.1 += spec.speed_y as f32 / PANORAMA_SPEED_UNITS;
        }
        self.update_fog();
        // The input box takes the keys while it is open.
        let mut input = if self.text_entry.is_some() {
            InputSnapshot::default()
        } else {
            self.input
        };
        // The presses the tap assist made, once.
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
        self.update_tap_to_walk(&input);
        self.events.set_walk_key(self.tap_walk_step_key());
        self.events.world.choice_hit = self.choice_hit_layout();
        let world = MapCollision::new(&self.map, &self.tileset);
        let signal = self
            .events
            .tick(&mut self.player, &input, &self.map.events, &world);
        match signal {
            // The interpreter started the transfer's transition;
            // the frame shown before the move is copied below.
            Some(InterpreterSignal::MapTransfer {
                target: TRANSFER_TARGET_HERO,
                map_id,
                x,
                y,
                direction,
                ..
            }) => {
                if let Err(error) = self.transfer_to(map_id, HalfPoint { x, y }) {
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
            Some(InterpreterSignal::GameLoaded {
                map_id,
                x,
                y,
                direction,
                events,
                tiles,
                hero_opacity,
            }) => self.transfer_waiting(
                map_id,
                HalfPoint::of_tile(x, y),
                FollowUp::LoadedGame {
                    events,
                    tiles,
                    direction,
                    hero_opacity,
                },
            ),
            // Command 174: back to the title.
            Some(InterpreterSignal::ReturnToTitle) => {
                self.return_to_title();
                self.record_reset(RESET_BY_TITLE_COMMAND);
            }
            // Command 175: Game.exe sets its termination flag.
            Some(InterpreterSignal::ExitGame) => self.should_exit = true,
            _ => {}
        }
        self.advance_probe_replay(swipe.is_some());
        self.advance_touch_map();
        self.drive_drag_select();
        self.apply_map_chip_overwrites();
        self.apply_tileset_request();
        self.answer_text_input();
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
        self.capture_frozen_frame();
        self.load_transition_image();
        self.load_leader_sprite();
        self.load_follower_sprites();
        self.load_event_sheets();
        for command in self.events.take_unsupported() {
            let message = format!("skipped {}", self.describe(&command));
            self.record_fault(FaultCategory::SkippedOpcode, message);
            self.skipped.push(command);
        }
        for message in self.audio.take_errors() {
            self.record_fault(FaultCategory::MissingAudio, message);
        }
        self.load_picture_textures();
        self.load_shown_images();
        // The choice window's update runs every frame (from the
        // main loop), shown or not, then the message window's.
        self.cursor_pulse.step(self.window_skin.cursor_frames);
        let show_window = self.system_var(SYSTEM_SHOW_CHOICE_WINDOW);
        let choosing = self.events.interpreter.choices().is_some();
        self.choice_fade.step(choosing, show_window);
        self.continue_icon.step(self.window_skin.pause_frames);
        self.update_camera();
    }

    /// The interaction a tap walk is going to make, until the hero has pressed Confirm, or the
    /// walk was ended.
    pub fn tap_interaction(&self) -> Option<TapInteraction> {
        self.tap_interaction
    }

    /// Whether the hero is walking to a tapped tile.
    pub fn is_tap_walking(&self) -> bool {
        self.tap_route.is_some()
    }

    /// Walks the hero to `target_tile` by auto-move (route command 61, the
    /// large search budget, "Skip" when blocked). Returns `false`, doing
    /// nothing, while an event runs or the input box is open: dialogue and
    /// choices are never interrupted.
    ///
    /// With [`Self::tap_interact`] on, a tap on a tile that holds a map event with an active
    /// action-key page (trigger 0, the page shown now) instead walks to the tile, nearest by path
    /// length, from which pressing the action key would reach that event
    /// ([`Self::plan_tap_interaction`]), turns the hero toward it and presses Confirm once, as
    /// if the player had walked there, faced it and pressed the key. The ring stays on the
    /// tapped tile. A tap on such an event with no reachable stand tile walks as a tap always
    /// did, and does not interact. A hero already standing where the key would reach the event
    /// turns and presses at once, without a walk.
    ///
    /// An `EASYWolf` host rule, not Game.exe behaviour. The press is made by
    /// [`Self::update_tap_to_walk`] when the walk ends.
    pub fn start_tap_to_walk(&mut self, target_tile: (i32, i32)) -> bool {
        if self.events.is_busy() || self.text_entry.is_some() {
            return false;
        }
        self.tap_interaction = None;
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        let plan = self
            .tap_interact
            .then(|| self.plan_tap_interaction(target_tile))
            .flatten();
        let goal = plan.map_or(target_tile, |plan| plan.stand);
        if let Some(plan) = plan {
            self.tap_ring = Some(TapRing::at_tile(target_tile, tile_size));
            if self.hero_rests_on(plan.stand) {
                self.cancel_tap_to_walk();
                self.press_for(plan);
                return true;
            }
            self.tap_interaction = Some(plan);
        }
        let route = MovementRoute {
            unknown: [0; 5],
            flags: ROUTE_SKIP,
            commands: vec![RouteCommand {
                id: route::AUTO_MOVE_LARGE,
                args: vec![goal.0, goal.1],
            }],
        };
        // A step an earlier route of the hero's tried is not this walk's.
        self.events.hero.take_step_attempt();
        self.events.hero.force_route(route.clone());
        self.tap_route = Some(route);
        self.tap_ring = Some(TapRing::at_tile(target_tile, tile_size));
        true
    }

    /// The direction key the parallel interpreters' key reads (command 123, basic keys) see as
    /// held this tick: the direction of the hero's step while a tap walk
    /// ([`Self::start_tap_to_walk`]) is under way and the hero is stepping, else none. A game
    /// that waits for "any direction" on a map (a v2.x Wolf game's room-name label, Common Event 76)
    /// is written for a player on the keys; a tap walk sends none, so without this its label
    /// would never end.
    ///
    /// An `EASYWolf` host rule, not Game.exe behaviour. It feeds only that read
    /// ([`EventRunner::set_walk_key`]): not the hero's own input (the walk would drive itself),
    /// not [`Self::update_tap_to_walk`] (it would cancel the walk), not the confirm, cancel and
    /// sub keys, the keyboard and pad devices or the mouse. A read still counts as a basic-key
    /// read ([`EventWorld::basic_key_reads`]), as for a real key.
    fn tap_walk_step_key(&self) -> Option<Direction> {
        (self.tap_route.is_some() && self.player.is_moving).then_some(self.player.facing)
    }

    /// Stops a walk begun by [`Self::start_tap_to_walk`], and the interaction it was going to
    /// make; a route an event gave the hero is left alone.
    pub fn cancel_tap_to_walk(&mut self) {
        self.tap_interaction = None;
        if let Some(route) = self.tap_route.take()
            && self.events.hero.forced_route() == Some(&route)
        {
            self.events.hero.cancel_forced_route();
        }
    }

    /// Whether the hero stands at rest exactly on the middle of `tile`.
    fn hero_rests_on(&self, tile: (i32, i32)) -> bool {
        let player = &self.player;
        !player.is_moving && player.half == (0, 0) && (player.tile_x, player.tile_y) == tile
    }

    /// Where the hero would stand to reach the event on `tile` with the action key, if a tap on
    /// `tile` is one on a map event with an active action-key page and some tile can be reached
    /// from which the key reaches it.
    ///
    /// "The event holds the tile" is [`EventRunner::event_tiles`], the cells the path search
    /// holds for it; "the key reaches it" is [`EventRunner::action_targets`], asked of a copy of
    /// the hero placed on each tile within [`TAP_INTERACT_RADIUS`] of `tile` that it can stand on
    /// (the map lets it land and no solid event holds it), facing each way. The nearest by path
    /// length wins ([`EventRunner::hero_walk_length`], the search the walk's own route starts
    /// with), then the nearest to `tile` by Manhattan distance, then the facing in the order up,
    /// down, left, right, then the tile in row order. At most [`TAP_INTERACT_SEARCHES`] stand
    /// tiles are searched, the nearest to the hero by Manhattan distance first.
    fn plan_tap_interaction(&self, tile: (i32, i32)) -> Option<TapInteraction> {
        let events = &self.map.events;
        let holders: Vec<usize> = (0..events.len())
            .filter(|&index| {
                let action = self
                    .events
                    .active_page_at(index, &events[index])
                    .is_some_and(|page| page.trigger_type == TRIGGER_ACTION_KEY);
                action
                    && self
                        .events
                        .actors
                        .get(index)
                        .is_some_and(|actor| !actor.is_erased())
                    && self.events.event_tiles(events, index).contains(&tile)
            })
            .collect();
        if holders.is_empty() {
            return None;
        }
        let world = MapCollision::new(&self.map, &self.tileset);
        let solid = self.events.solid_event_tiles(events);
        let mut stands: Vec<((i32, i32), Direction)> = Vec::new();
        for dy in -TAP_INTERACT_RADIUS..=TAP_INTERACT_RADIUS {
            for dx in -(TAP_INTERACT_RADIUS - dy.abs())..=(TAP_INTERACT_RADIUS - dy.abs()) {
                let stand = (tile.0 + dx, tile.1 + dy);
                if !world.can_land(stand.0, stand.1) || solid.contains(&stand) {
                    continue;
                }
                for facing in TAP_INTERACT_FACINGS {
                    let mut hero = self.player.clone();
                    hero.warp_to(HalfPoint::of_tile(stand.0, stand.1));
                    hero.facing = facing;
                    let reached = self.events.action_targets(events, &world, &hero);
                    if holders.iter().any(|index| reached.contains(index)) {
                        stands.push((stand, facing));
                    }
                }
            }
        }
        let hero = (self.player.tile_x, self.player.tile_y);
        let apart = |a: (i32, i32), b: (i32, i32)| a.0.abs_diff(b.0) + a.1.abs_diff(b.1);
        let mut tiles: Vec<(i32, i32)> = stands.iter().map(|&(stand, _)| stand).collect();
        tiles.sort_by_key(|&stand| (apart(stand, hero), stand.1, stand.0));
        tiles.dedup();
        if tiles.len() > TAP_INTERACT_SEARCHES {
            log::debug!(
                "tap on {tile:?}: {} stand tiles, only the nearest {TAP_INTERACT_SEARCHES} searched",
                tiles.len()
            );
            tiles.truncate(TAP_INTERACT_SEARCHES);
        }
        let lengths: HashMap<(i32, i32), usize> = tiles
            .into_iter()
            .filter_map(|stand| {
                let length = if self.hero_rests_on(stand) {
                    Some(0)
                } else {
                    self.events
                        .hero_walk_length(events, &world, &self.player, stand)
                };
                length.map(|length| (stand, length))
            })
            .collect();
        let (stand, facing) = stands
            .into_iter()
            .filter(|(stand, _)| lengths.contains_key(stand))
            .min_by_key(|&(stand, facing)| {
                let order = TAP_INTERACT_FACINGS
                    .iter()
                    .position(|&candidate| candidate == facing);
                (lengths[&stand], apart(stand, tile), order, stand.1, stand.0)
            })?;
        let event = *holders.iter().find(|&&index| {
            let mut hero = self.player.clone();
            hero.warp_to(HalfPoint::of_tile(stand.0, stand.1));
            hero.facing = facing;
            self.events
                .action_targets(events, &world, &hero)
                .contains(&index)
        })?;
        Some(TapInteraction {
            event,
            stand,
            facing,
            tile,
        })
    }

    /// Turns the hero as `plan` says and, if the action key would still reach the event from
    /// here, presses Confirm once (the pulse the next tick reads). If it would not (an event that
    /// moves has left, the hero is elsewhere) nothing is done at all: no turn, no press.
    fn press_for(&mut self, plan: TapInteraction) {
        if !self.hero_rests_on(plan.stand) || self.events.is_busy() {
            return;
        }
        let mut hero = self.player.clone();
        hero.facing = plan.facing;
        let world = MapCollision::new(&self.map, &self.tileset);
        if self
            .events
            .action_targets(&self.map.events, &world, &hero)
            .contains(&plan.event)
        {
            self.player.facing = plan.facing;
            self.assist_pulse.0 = true;
        }
    }

    /// One tick of tap-to-walk, before the events run: an event that
    /// started since the last tick, a direction key or cancel ends the walk,
    /// a finished route clears it, and a new press of the left button on an
    /// idle map starts one. The tap's pulse moves on a tick.
    ///
    /// A walk to an event ([`Self::tap_interact`], see [`Self::start_tap_to_walk`]) that ends
    /// with the hero at rest on the planned stand tile turns the hero and presses Confirm once
    /// if the action key still reaches the event from there, so a moving event that has left
    /// is not talked to. A walk that was cancelled (a direction key, Cancel, an event, a new tap,
    /// a map change, the title), one an event's route took over, and one that ended anywhere
    /// else make no press and no turn. A click on a desktop goes through the same mouse state,
    /// so it interacts too.
    ///
    /// A walk whose last step was refused (a blocked tile, a solid event) bumps what a held key
    /// would ([`EventRunner::bump_refused_hero_step`]): an event whose player-touch area covers
    /// tiles the hero cannot enter starts. Only this walk does; a route an event gave the hero
    /// does not.
    ///
    /// An `EASYWolf` host rule, not Game.exe behaviour. "An event starts" is
    /// the main event's busy flag rising ([`EventRunner::is_busy`], the flag
    /// that also refuses a new walk): a parallel map or common event runs on
    /// its own interpreters and never raises it. The walk also ends in
    /// [`Self::load_transfer`] and [`Self::return_to_title`].
    fn update_tap_to_walk(&mut self, input: &InputSnapshot) {
        let running = self.events.is_busy();
        if running && !self.event_was_running {
            self.cancel_tap_to_walk();
        }
        self.event_was_running = running;
        if let Some(ring) = &mut self.tap_ring {
            ring.tick();
            if ring.is_finished() {
                self.tap_ring = None;
            }
        }
        if let Some(route) = &self.tap_route {
            if input.up || input.down || input.left || input.right || input.cancel {
                self.cancel_tap_to_walk();
            } else {
                // The step the walk tried last is the hero's own while the slot holds the walk's
                // route, or nothing (the route ended with it): the walk ran into a blocked tile or
                // a solid event and ends, so it bumps what a held key would.
                let hero_route = self.events.hero.forced_route();
                let ours = hero_route.is_none() || hero_route == Some(route);
                let kept = hero_route == Some(route);
                if ours {
                    let world = MapCollision::new(&self.map, &self.tileset);
                    self.events.bump_refused_hero_step(&self.map.events, &world);
                }
                if !kept {
                    // The route ended, or an event gave the hero its own.
                    self.tap_route = None;
                    if !ours {
                        self.tap_interaction = None;
                    }
                }
            }
        }
        // The walk to an event is over: once the hero has come to rest, it talks (or, if the
        // event has gone, does nothing). A key or an event ends the wait.
        if self.tap_route.is_none()
            && let Some(plan) = self.tap_interaction
        {
            let keyed = input.up || input.down || input.left || input.right || input.cancel;
            if keyed || self.events.is_busy() {
                self.tap_interaction = None;
            } else if !self.player.is_moving {
                self.tap_interaction = None;
                self.press_for(plan);
            }
        }
        let pressed = input.mouse.left && !self.mouse_was_down;
        self.mouse_was_down = input.mouse.left;
        // A game that reads the mouse has its own click handling, for a while after its last read
        // (the flag tells what the previous tick did: the events run after this).
        self.mouse_hold = if self.events.world.mouse_polled {
            MOUSE_OWNERSHIP_TICKS
        } else {
            self.mouse_hold.saturating_sub(1)
        };
        if !(self.tap_to_walk && pressed) || self.mouse_hold > 0 {
            return;
        }
        // Pixels of the logical screen to a tile of the map; a camera is a
        // few thousand pixels at most, so the whole-pixel cast is exact.
        #[allow(clippy::cast_possible_truncation)]
        let camera = (self.camera.x as i32, self.camera.y as i32);
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX).max(1);
        let world_x = input.mouse.x.saturating_add(camera.0);
        let world_y = input.mouse.y.saturating_add(camera.1);
        self.start_tap_to_walk((world_x.div_euclid(tile_size), world_y.div_euclid(tile_size)));
    }

    /// Restarts the game as it began (command 174): events, variables,
    /// party and screen effects are reset, the music stops, and the hero is
    /// back where a new game starts, facing down. The system variables are
    /// those `Game.dat` gave.
    pub fn return_to_title(&mut self) {
        self.title_returns = self.title_returns.wrapping_add(1);
        self.cancel_tap_to_walk();
        self.tap_ring = None;
        self.event_was_running = false;
        self.mouse_hold = 0;
        self.events.reset_game();
        let info = self.start.system_info;
        let variables = &mut self.events.world.variables;
        info.apply(variables);
        info.apply_window_defaults(variables);
        // Whether a new game starts the play time over is not confirmed; see `PlayTime`.
        self.play_time.new_game(variables);
        self.frozen_frame = None;
        self.text_entry = None;
        self.mixer.request(
            self.audio.as_ref(),
            AudioRequest::Bgm(BgmChange::Stop { fade: 0 }),
        );
        let (x, y) = self.start.at;
        match self.start.map_id {
            Some(map_id) if self.events.map_id != map_id => {
                self.transfer_waiting(map_id, HalfPoint::of_tile(x, y), FollowUp::ReturnToTitle);
            }
            _ => {
                self.player.warp_to(HalfPoint::of_tile(x, y));
                self.events.reset_actors(&self.map.events);
                self.finish_return_to_title();
            }
        }
    }

    /// The player's F12: back to the title as command 174 does it, and
    /// system variable 120 reads 1 so the title's events can tell.
    pub fn soft_reset(&mut self) {
        self.return_to_title();
        self.record_reset(RESET_BY_F12);
    }

    /// Writes system variable 120 ([`SYSTEM_RESET_HISTORY`]) after a reset
    /// set the system variables back to their boot values.
    fn record_reset(&mut self, by: i32) {
        self.events
            .world
            .variables
            .system
            .insert(SYSTEM_RESET_HISTORY, by);
    }

    /// What a return to the title does once the hero is on the start map.
    fn finish_return_to_title(&mut self) {
        self.events.map_id = self.start.map_id.unwrap_or(UNKNOWN_MAP_ID);
        self.events.refresh_map_loop();
        self.player.facing = Direction::Down;
        self.update_camera();
    }

    /// Transfers the hero to `at` on map `map_id` and then does `follow_up`.
    /// A map in the archive of a streamed game that is not fetched yet is
    /// waited for ([`Self::pending_transfer`]): the game holds still and the
    /// follow-up is done when [`Self::resume_pending_transfer`] moves the
    /// hero, or when the transfer is given up on. A map that cannot be loaded
    /// is skipped with a warning, the follow-up done all the same.
    fn transfer_waiting(&mut self, map_id: u32, at: HalfPoint, follow_up: FollowUp) {
        match self.transfer_to(map_id, at) {
            Err(TransferError::PendingHydration { .. }) => {
                self.pending_follow_up = Some(follow_up);
            }
            Ok(()) => self.finish_transfer(follow_up, true),
            Err(error) => {
                let skipped = match follow_up {
                    FollowUp::LoadedGame { .. } => "loaded position",
                    FollowUp::ReturnToTitle => "return to title",
                };
                self.record_fault(
                    FaultCategory::ScriptError,
                    format!("{skipped} skipped: {error:?}"),
                );
                self.finish_transfer(follow_up, false);
            }
        }
    }

    /// Does what follows a transfer that `moved` the hero or did not.
    fn finish_transfer(&mut self, follow_up: FollowUp, moved: bool) {
        match follow_up {
            FollowUp::LoadedGame {
                events,
                tiles,
                direction,
                hero_opacity,
            } => {
                if moved {
                    if let Some(tiles) = tiles {
                        tiles.apply_to(&mut self.map);
                    }
                    self.events.restore_events(&events, &self.map.events);
                }
                if let Some(facing) = Direction::from_numpad(direction) {
                    self.player.facing = facing;
                }
                // The event that ended in the load may have hidden the hero (the game over
                // fades her out): she is as the save held her, not as that event left her.
                if let Some(opacity) = hero_opacity {
                    self.events.hero.opacity = opacity;
                }
            }
            FollowUp::ReturnToTitle => self.finish_return_to_title(),
        }
    }

    /// Writes the rectangles command 242 overwrote into the map, and
    /// reconnects the autotiles around them.
    fn apply_map_chip_overwrites(&mut self) {
        let overwrites = std::mem::take(&mut self.events.world.map_chip_overwrites);
        if overwrites.is_empty() {
            return;
        }
        let mut grid = TileGrid {
            tiles: &mut self.map.tiles,
            width: i32::try_from(self.map.width).unwrap_or(i32::MAX),
            height: i32::try_from(self.map.height).unwrap_or(i32::MAX),
        };
        for overwrite in &overwrites {
            grid.overwrite(overwrite);
        }
    }

    /// Gives the map on screen the tileset command 241 named: its
    /// passability, base image and autotile images. The map's events keep
    /// their sheets. Without game files only the map's ID changes.
    fn apply_tileset_request(&mut self) {
        let Some(tileset_id) = self.events.world.tileset_request.take() else {
            return;
        };
        if tileset_id == self.map.tileset_id {
            return;
        }
        self.map.tileset_id = tileset_id;
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let assets =
            AssetLoader::load_map_assets(files, &self.map, self.tile_size, &mut Vec::new());
        self.tileset = assets.tileset;
        self.base_texture = assets.base_texture;
        self.autotile_textures = assets.autotile_textures;
    }

    /// `command` with where it is: the common event's name, or the map
    /// event.
    pub fn describe(&self, command: &UnsupportedCommand) -> String {
        let place = match command.common_event {
            Some(id) => {
                let name = self.events.world.common_events.get(id);
                format!(
                    "common event {id} \"{}\"",
                    name.map_or("?", |c| c.name.as_str())
                )
            }
            None => format!(
                "map {} event {}",
                command.scope.map_id, command.scope.event_id
            ),
        };
        format!(
            "command {} {:?} at line {} of {place}",
            command.opcode, command.int_args, command.index
        )
    }

    /// Moves the characters in the game's own unit: half tiles
    /// when Game.dat settings byte 8 is not 1, as in the Sample Game. That is
    /// already the unit from [`Self::new`]; this restores it after a caller
    /// changed `events.step_unit`.
    pub fn use_game_step_unit(&mut self) {
        self.events.step_unit = self.game_step_unit;
    }

    /// Answers a keyboard input the events wait on: through the input box
    /// when [`Self::interactive_text_input`], else with
    /// [`Self::text_input_answer`] at once.
    fn answer_text_input(&mut self) {
        let Some(request) = self.events.world.text_input.request() else {
            self.text_entry = None;
            return;
        };
        if !self.interactive_text_input {
            let answer = self
                .text_input_answer
                .clone()
                .map_or(TextInputAnswer::Cancelled, TextInputAnswer::Entered);
            self.events.world.text_input.answer(answer);
            return;
        }
        let entry = self
            .text_entry
            .get_or_insert_with(|| TextEntry::new(request));
        self.events.world.text_input.set_typed(entry.text());
    }

    /// A key or typed text for the open input box; ignored without one.
    /// Enter answers the input with the text, Escape cancels it when the
    /// command allows (flag `0x1000`).
    pub fn text_entry_key(&mut self, key: EntryKey) {
        let Some(entry) = self.text_entry.as_mut() else {
            return;
        };
        let answer = entry.apply(key);
        self.events.world.text_input.set_typed(entry.text());
        if let Some(answer) = answer {
            self.events.world.text_input.answer(answer);
            self.text_entry = None;
        }
    }

    /// Loads the rule image command 160 chose (Game.exe loads it with the
    /// command), once per file.
    fn load_transition_image(&mut self) {
        let world = &self.events.world;
        let rows = [
            world.transition.image,
            world.screen_transition.overlay().and_then(|o| o.image),
        ];
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut missing = Vec::new();
        for file in rows
            .into_iter()
            .flatten()
            .filter_map(|row| world.transition_image_file(row))
        {
            if let std::collections::hash_map::Entry::Vacant(slot) =
                self.transition_images.entry(file)
            {
                let texture = load_picture_texture(files, slot.key());
                if texture.is_none() {
                    missing.push(format!("transition image {:?} not found", slot.key()));
                }
                slot.insert(texture);
            }
        }
        for message in missing {
            self.record_fault(FaultCategory::MissingImage, message);
        }
    }

    /// Commands 130 and 162: the frozen frame fades out over
    /// the framebuffer, evenly or through command 160's rule image
    fn draw_transition(&mut self) {
        let (Some(overlay), Some(frozen)) = (
            self.events.world.screen_transition.overlay(),
            &self.frozen_frame,
        ) else {
            return;
        };
        let images = &self.transition_images;
        let rule = overlay
            .image
            .and_then(|row| self.events.world.transition_image_file(row))
            .and_then(|file| images.get(&file)?.as_ref());
        let shown = if self.ui_scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        };
        match rule {
            Some(rule) => apply_rule_transition(shown, frozen, rule, overlay.alpha),
            None => apply_transition(shown, frozen, overlay.alpha),
        }
    }

    /// Keeps the frame last drawn when the screen freezes (Game.exe copies
    /// the screen), until the transition that follows ends.
    /// Command 130 copies the frame shown at its start, and mode 2's second
    /// run the cleared screen.
    fn capture_frozen_frame(&mut self) {
        // The frame shown, at its resolution; before the first
        // render the presentation is not drawn yet.
        if self.ui_scale > 1 && self.presentation.width == 0 {
            self.upscale_scene();
        }
        let shown = if self.ui_scale > 1 {
            &self.presentation
        } else {
            &self.framebuffer
        };
        let screen = &mut self.events.world.screen_transition;
        match screen.take_capture() {
            Some(ScreenCapture::Shown) => self.frozen_frame = Some(shown.clone()),
            Some(ScreenCapture::Cleared) => {
                let mut cleared = shown.clone();
                cleared.clear(self.clear_color);
                self.frozen_frame = Some(cleared);
            }
            None if !screen.frozen && !screen.is_running() => self.frozen_frame = None,
            None if self.frozen_frame.is_none() => {
                self.frozen_frame = Some(shown.clone());
            }
            None => {}
        }
    }

    /// Draws the player with the party leader's sprite (command 270) when
    /// events change it. The hero is party slot 0 in Game.exe, so a leader
    /// taken away (removed, erased, a saved empty slot loaded) leaves the
    /// hero without a graphic until the next one is set; a leader
    /// the party never changed keeps the starting graphic.
    fn load_leader_sprite(&mut self) {
        let leader = self.events.world.party.leader();
        if leader == self.leader_sprite {
            if self.leader_waiting {
                self.load_leader_sheet();
            }
            return;
        }
        self.leader_sprite = leader.to_owned();
        self.leader_layout = SheetLayout::from_path(&self.leader_sprite);
        self.leader_waiting = false;
        if self.leader_sprite.is_empty() {
            self.player_texture = None;
            return;
        }
        self.load_leader_sheet();
    }

    /// Loads the leader's sheet. One in the game's archive that is not
    /// fetched yet is asked for again next frame instead of reported
    /// missing.
    fn load_leader_sheet(&mut self) {
        let Some(files) = self.files.clone() else {
            self.leader_waiting = false;
            return;
        };
        let leader = self.leader_sprite.clone();
        match load_picture_texture(&*files, &leader) {
            Some(texture) => {
                self.player_texture = Some(texture);
                self.leader_waiting = false;
            }
            None if files.is_pending(&data_path(&leader)) => self.leader_waiting = true,
            None => {
                self.leader_waiting = false;
                self.record_fault(
                    FaultCategory::MissingSprite,
                    format!("leader sprite {leader:?} not found"),
                );
            }
        }
    }

    /// Loads the sheet of each party follower (slots 1..=5 of command 270)
    /// whose sprite changed, or is still downloading; an empty slot has none.
    fn load_follower_sprites(&mut self) {
        for slot in 0..FOLLOWER_COUNT {
            // A sheet set by route command 44 on the follower wins over the
            // party's.
            let sprite = self
                .events
                .follower_actor(slot)
                .and_then(|actor| actor.sprite.as_deref())
                .unwrap_or_else(|| self.events.world.party.sprite(slot + 1));
            if sprite == self.follower_sprites[slot] {
                if self.follower_waiting[slot] {
                    self.load_follower_sheet(slot);
                }
                continue;
            }
            self.follower_sprites[slot] = sprite.to_owned();
            self.follower_layouts[slot] = SheetLayout::from_path(sprite);
            self.follower_textures[slot] = None;
            self.follower_waiting[slot] = false;
            if self.follower_sprites[slot].is_empty() {
                continue;
            }
            self.load_follower_sheet(slot);
        }
    }

    /// Loads the sheet of follower `slot`, as [`Self::load_leader_sheet`]
    /// does the leader's.
    fn load_follower_sheet(&mut self, slot: usize) {
        let Some(files) = self.files.clone() else {
            self.follower_waiting[slot] = false;
            return;
        };
        let sprite = self.follower_sprites[slot].clone();
        match load_picture_texture(&*files, &sprite) {
            Some(texture) => {
                self.follower_textures[slot] = Some(texture);
                self.follower_waiting[slot] = false;
            }
            None if files.is_pending(&data_path(&sprite)) => self.follower_waiting[slot] = true,
            None => {
                self.follower_waiting[slot] = false;
                self.record_fault(
                    FaultCategory::MissingSprite,
                    format!("follower sprite {sprite:?} not found"),
                );
            }
        }
    }

    /// Notes which character sheets of the map's events are in the game's
    /// archive and not fetched yet ([`Self::load_event_sheets`] loads them
    /// when they arrive).
    fn watch_event_sheets(&mut self) {
        self.waiting_sheets.clear();
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut seen = HashSet::new();
        self.waiting_sheets = self
            .map
            .events
            .iter()
            .flat_map(|event| &event.pages)
            .map(|page| page.graphic_name.as_str())
            .filter(|name| !name.is_empty() && seen.insert(*name))
            .filter(|name| !self.event_textures.contains_key(*name))
            .filter(|name| {
                event_sheet_paths(name)
                    .iter()
                    .any(|path| files.is_pending(path))
            })
            .map(str::to_owned)
            .collect();
    }

    /// Loads the character sheets the events draw that are not loaded yet:
    /// those [`Self::watch_event_sheets`] found waiting that have arrived,
    /// and any a page or route command 44 (an event's or the hero's
    /// `sprite`) names that the map's load did not cover. A sheet the
    /// archive does not have is reported once and kept in
    /// [`Self::missing_sprites`]; the renderer skips a character whose sheet
    /// is not loaded.
    fn load_event_sheets(&mut self) {
        let Some(files) = self.files.as_deref() else {
            self.waiting_sheets.clear();
            return;
        };
        let mut wanted = std::mem::take(&mut self.waiting_sheets);
        let pages = self
            .map
            .events
            .iter()
            .flat_map(|event| &event.pages)
            .map(|page| page.graphic_name.as_str());
        let actors = self
            .events
            .actors
            .iter()
            .filter_map(|actor| actor.sprite.as_deref());
        for name in pages
            .chain(actors)
            .chain(self.events.hero.sprite.as_deref())
        {
            if !name.is_empty()
                && !self.event_textures.contains_key(name)
                && !self.missing_sprites.contains(name)
                && !wanted.iter().any(|waiting| waiting == name)
            {
                wanted.push(name.to_owned());
            }
        }
        let mut missing = Vec::new();
        for name in wanted {
            if let Some(texture) = load_event_texture(files, &name) {
                self.event_textures.insert(name, texture);
            } else if event_sheet_paths(&name)
                .iter()
                .any(|path| files.is_pending(path))
            {
                // Asked for again next frame.
                self.waiting_sheets.push(name);
            } else {
                log::warn!("Missing or unresolvable character sprite: {name:?}");
                missing.push(name);
            }
        }
        for name in missing {
            self.record_fault(
                FaultCategory::MissingSprite,
                format!("character sprite {name:?} not found"),
            );
            self.missing_sprites.insert(name);
        }
    }

    /// The files of the pictures in the scene now, whose images the frame needs.
    fn shown_picture_files(&self) -> HashSet<String> {
        self.events
            .world
            .pictures
            .iter()
            .filter(|(_, picture)| is_picture_active_and_visible(picture))
            .filter_map(|(_, picture)| drawn_by_file(picture).map(str::to_owned))
            .collect()
    }

    /// Loads the image of every shown picture not loaded yet, decoding new
    /// ones concurrently, then drops the pictures that are no longer shown
    /// when the cache is over its budget ([`Self::set_texture_budget`]).
    fn load_picture_textures(&mut self) {
        self.capture_screenshot_pictures();
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let pictures = &self.events.world.pictures;
        self.picture_budget.touch_names(
            pictures
                .iter()
                .filter(|(_, p)| is_picture_active_and_visible(p))
                .filter_map(|(_, p)| drawn_by_file(p)),
        );
        // The steady state, every shown picture loaded or given up on and
        // nothing to drop: no table to build.
        let has_unloaded = pictures.iter().any(|(_, picture)| {
            is_picture_active_and_visible(picture)
                && drawn_by_file(picture).is_some_and(|file| {
                    !SCREENSHOT_PICTURES.contains(&file)
                        && !self.picture_textures.contains_key(file)
                        && !self.missing_pictures.contains(file)
                })
        });
        if !has_unloaded && self.picture_budget.fits(&self.picture_textures) {
            return;
        }
        let shown = self.shown_picture_files();
        let mut wanted = HashSet::new();
        // A movie is not an image: a transparent pixel stands in for it.
        for file in shown.iter().filter(|file| is_video_file(file)) {
            if !self.picture_textures.contains_key(file.as_str())
                && let Ok(blank) = Texture::from_rgba(1, 1, vec![Color::TRANSPARENT])
            {
                self.picture_textures.insert(file.clone(), blank);
            }
        }
        let requests: Vec<_> = self
            .events
            .world
            .pictures
            .iter()
            .filter(|(_, picture)| is_picture_active_and_visible(picture))
            .filter_map(|(_, picture)| drawn_by_file(picture))
            .filter(|file| {
                !SCREENSHOT_PICTURES.contains(file)
                    && !self.picture_textures.contains_key(*file)
                    && !self.missing_pictures.contains(*file)
                    && wanted.insert(*file)
            })
            .map(|file| (file.to_owned(), vec![data_path(file)]))
            .collect();
        let mut missing = Vec::new();
        for (file, texture) in load_textures(files, requests) {
            match texture {
                Some(texture) => {
                    self.picture_textures.insert(file, texture);
                }
                // One still downloading is asked for again next frame.
                None if files.is_pending(&data_path(&file)) => {}
                None => missing.push(file),
            }
        }
        for file in missing {
            self.record_fault(
                FaultCategory::MissingPicture,
                format!("picture {file:?} not found"),
            );
            self.missing_pictures.insert(file);
        }
        self.picture_budget
            .enforce(&mut self.picture_textures, &shown);
    }

    /// Binds the framebuffer to the pictures that show a screenshot
    /// (`<SCREENSHOT>`, `<MAP_SCREENSHOT>`): the capture is taken when the
    /// picture first shows, and dropped once nothing shows it, so showing it
    /// again captures the screen as it is then.
    fn capture_screenshot_pictures(&mut self) {
        let shown = |host: &Self, name: &str| {
            host.events.world.pictures.iter().any(|(_, picture)| {
                is_picture_active_and_visible(picture) && drawn_by_file(picture) == Some(name)
            })
        };
        for name in SCREENSHOT_PICTURES {
            if !shown(self, name) {
                self.picture_textures.remove(name);
            } else if !self.picture_textures.contains_key(name)
                && let Ok(texture) = Texture::from_rgba(
                    self.framebuffer.width,
                    self.framebuffer.height,
                    self.framebuffer.pixels.clone(),
                )
            {
                self.picture_textures.insert(name.to_owned(), texture);
            }
        }
    }

    /// Sets how many bytes of decoded pictures the host keeps (`None`: all of
    /// them; the default is 512 MiB on a desktop and 128 MiB in a browser or on Android). Over the budget, the pictures shown least
    /// recently are dropped and decoded again from the game's files when shown again; a picture
    /// on screen is never dropped, so a scene needing more than the budget keeps what it shows.
    /// What is drawn does not depend on the budget.
    pub fn set_texture_budget(&mut self, bytes: Option<usize>) {
        self.picture_budget.set_limit(bytes);
    }

    /// The budget of decoded pictures ([`Self::set_texture_budget`]).
    pub fn texture_budget(&self) -> Option<usize> {
        self.picture_budget.limit()
    }

    /// How many decoded pictures were dropped to fit the budget so far.
    pub fn texture_evictions(&self) -> u64 {
        self.picture_budget.evictions()
    }

    /// Gives memory back when the operating system asks for it, whatever the texture budget.
    /// Pictures in the scene now are never dropped; the others are decoded again from the game's
    /// files when shown again, and the glyphs rasterised again when drawn, so what is drawn does
    /// not change.
    ///
    /// - [`MemoryPressureLevel::Moderate`] drops the pictures not shown for ten seconds (600
    ///   ticks).
    /// - [`MemoryPressureLevel::Critical`] and [`MemoryPressureLevel::Hidden`] drop every picture
    ///   off the scene and the glyph caches.
    ///
    /// Returns how many pictures it dropped.
    pub fn trim_memory(&mut self, level: MemoryPressureLevel) -> usize {
        let shown = self.shown_picture_files();
        let dropped = self
            .picture_budget
            .trim(&mut self.picture_textures, &shown, level);
        if level != MemoryPressureLevel::Moderate {
            self.fonts.borrow().trim_glyph_caches();
        }
        dropped
    }

    /// Loads the icons and images of the message and the text pictures
    /// shown.
    fn load_shown_images(&mut self) {
        let message = self.events.shown_message().map(|message| &message.lines);
        let pictures = || {
            self.events
                .world
                .pictures
                .iter()
                .filter_map(|(_, picture)| match &picture.source {
                    PictureSource::Text(text) => Some(text),
                    _ => None,
                })
        };
        let all_images = || {
            message
                .into_iter()
                .chain(pictures())
                .flat_map(inline_images)
        };
        // Everything loaded or given up on: nothing to collect.
        if all_images().all(|image| {
            self.inline_images.contains_key(image) || self.missing_images.contains(image)
        }) {
            return;
        }
        let images: Vec<InlineImage> = all_images().cloned().collect();
        self.load_inline_images(images);
    }

    /// Loads every icon and image of `text` not loaded or tried yet.
    pub fn load_images(&mut self, text: &ExpandedText) {
        let images: Vec<InlineImage> = inline_images(text).cloned().collect();
        self.load_inline_images(images);
    }

    fn load_inline_images(&mut self, images: Vec<InlineImage>) {
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut missing = Vec::new();
        for image in images {
            if self.inline_images.contains_key(&image) || self.missing_images.contains(&image) {
                continue;
            }
            match load_inline_image(files, &image) {
                Some(texture) => {
                    self.inline_images.insert(image, texture);
                }
                None if files.is_pending(&data_path(&image.file())) => {}
                None => missing.push(image),
            }
        }
        for image in missing {
            let warning = match &image {
                InlineImage::Icon(id) => format!("icon {id} not found"),
                InlineImage::File(path) => format!("text image {path:?} not found"),
            };
            self.record_fault(FaultCategory::MissingImage, warning);
            self.missing_images.insert(image);
        }
    }

    /// Hands the layout the system variables it reads as it breaks lines:
    /// 158 "Line Spacing". (159 "Choice Separation" is read where the
    /// choice window is placed.)
    /// The window title the game has set through system string 60, the template filled in;
    /// `None` while it is empty, when the window keeps the game's own title.
    pub fn title_bar(&self) -> Option<String> {
        let template = self
            .events
            .world
            .variables
            .system_string(SYSTEM_STRING_TITLE_BAR);
        (!template.is_empty()).then(|| {
            title_bar(
                template,
                &self.start.title_main,
                &self.start.title_plus,
                false,
            )
        })
    }

    /// Whether the game has the touch-to-mouse conversion on (system variable 163, 1 at boot);
    /// the front end hands it to its [`PointerInput`] ([`PointerInput::set_touch_conversion`]).
    pub fn touch_conversion(&self) -> bool {
        self.events
            .world
            .variables
            .system_var(SYSTEM_TOUCH_TO_MOUSE)
            != 0
    }

    fn sync_text_variables(&mut self) {
        let spacing = self.system_var(SYSTEM_LINE_SPACING);
        self.fonts.borrow_mut().set_message_spacing(spacing);
    }

    fn system_var(&self, n: u32) -> i32 {
        self.events.world.variables.system_var(n)
    }

    /// How the choice window is drawn this frame.
    fn choice_look(&self) -> ChoiceLook {
        let frames = self.window_skin.cursor_frames;
        let blend = self.system_var(SYSTEM_CURSOR_BLEND);
        ChoiceLook {
            cursor: CursorLook {
                opacity: self.cursor_pulse.opacity(),
                frame: self.cursor_pulse.frame(frames),
                additive: blend != 0,
            },
            opacity: self.choice_fade.opacity(),
            cursor_shown: self.choice_fade.cursor_shown(),
        }
    }

    /// Where the choice window goes and how far apart its rows are: system
    /// variables 3, 4, 26, 27 and 159.
    fn choice_placement(&self) -> ChoicePlacement {
        // Below version 2.30 the window has no margins: it is sized from the
        // tile size instead.
        let legacy = self.legacy_choice_window;
        ChoicePlacement {
            x: self.system_var(SYSTEM_CHOICE_WINDOW_X),
            y: self.system_var(SYSTEM_CHOICE_WINDOW_Y),
            center: self.choice_center,
            margin: (
                self.system_var(SYSTEM_CHOICE_MARGIN_X),
                self.system_var(SYSTEM_CHOICE_MARGIN_Y),
            ),
            separation: self.system_var(SYSTEM_CHOICE_SEPARATION),
            legacy_tile: legacy.then(|| self.system_var(SYSTEM_TILE_SIZE)),
        }
    }

    /// How many times larger than the logical screen the windows are laid
    /// out and drawn: retro text is laid out on the logical frame, the rest
    /// at the enlargement.
    fn window_scale(&self) -> u32 {
        if self.ui_scale > 1 && self.fonts.borrow().font_mode() == FontMode::Retro {
            1
        } else {
            self.ui_scale
        }
    }

    /// The message window's box on the logical screen, `(left, top, width,
    /// height)`; `None` without a message.
    pub fn message_window_box(&self) -> Option<(i32, i32, i32, i32)> {
        let message = self.events.shown_message()?;
        let scale = self.window_scale();
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        let mut fonts = self.fonts.borrow_mut();
        fonts.set_base_size(base_size);
        let style = WindowStyle {
            skin: &self.window_skin,
            images: &self.inline_images,
            fonts: &fonts,
            scale,
        };
        let screen = (
            self.framebuffer.width.saturating_mul(scale),
            self.framebuffer.height.saturating_mul(scale),
        );
        let (left, top, width, height) =
            message_window_rect(screen, &message.lines, self.message_origin(), style)?;
        let scale = i32::try_from(scale.max(1)).unwrap_or(1);
        let size = |pixels: u32| i32::try_from(pixels).unwrap_or(i32::MAX) / scale;
        Some((left / scale, top / scale, size(width), size(height)))
    }

    /// Reads a tap of the touch screen as a press, for a game whose windows
    /// ignore the mouse. True when it pressed something (at the next tick).
    ///
    /// An `EASYWolf` host option, not Game.exe's behaviour. With
    /// [`Self::tap_assist`] on, and only while variable 73 is 0 (the windows
    /// read the mouse themselves otherwise):
    /// - a tap anywhere on the game while a message is shown is a Confirm
    ///   press; the message window belongs to the game, so the tap is not
    ///   tested against its box;
    /// - with a choice window open, a tap on a row puts the cursor on it and
    ///   presses Confirm, and a tap elsewhere does nothing, except while a
    ///   `\!` holds the message above the choices: the window reads no
    ///   press then, so any tap releases the hold;
    /// - a two-finger tap is a Cancel press.
    ///
    /// With no message and no choice window shown, the tap is the mouse's
    /// alone (it may walk the hero, see [`Self::tap_to_walk`]). A Confirm
    /// tap starts no walk: the message keeps the events busy, and the walk
    /// is refused while they are.
    pub fn assist_tap(&mut self, tap: Tap) -> bool {
        // A click or a tap is never delayed by the hover's cooldown.
        self.failed_probe_root = None;
        // "Two-Finger Cancel" off: the second finger means nothing to the game.
        if tap == Tap::Two && !self.two_finger_cancel {
            return false;
        }
        if self.text_entry.is_some() {
            return false;
        }
        // The presses of a probe found are being made: a tap adds nothing, a
        // two-finger tap cancels them and goes back.
        if self.probe_replay.is_some() {
            if tap == Tap::Two {
                self.probe_replay = None;
                self.assist_pulse.1 = true;
            }
            return true;
        }
        // A script screen waiting for the basic keys: the touch navigation
        // mode owns the tap (no window is open then, and variable 73 only
        // concerns windows).
        if self.script_ui_active() {
            match tap {
                Tap::One(at) => self.tap_script_screen(at),
                Tap::Two => self.assist_pulse.1 = true,
            }
            return true;
        }
        if !self.tap_assist || self.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 1 {
            return false;
        }
        match tap {
            Tap::Two => self.assist_pulse.1 = true,
            Tap::One(at) => {
                if self.events.interpreter.choices().is_some() {
                    if !self.message_awaits_confirm() {
                        let settings = ChoiceHitSettings::of(&self.events.world.variables);
                        let row = self
                            .choice_hit_layout()
                            .and_then(|layout| layout.option_at(at, settings));
                        match row {
                            Some(option) if self.events.interpreter.set_choice_cursor(option) => {}
                            _ => return false,
                        }
                    }
                } else if self.events.shown_message().is_none() {
                    return false;
                }
                self.assist_pulse.0 = true;
            }
        }
        true
    }

    /// Whether a `\!` holds the message above the choices: the window reads no press then.
    fn message_awaits_confirm(&self) -> bool {
        self.events
            .shown_message()
            .is_some_and(wolf_core::message::ShownMessage::awaits_confirm)
    }

    /// Whether a drag moves the cursor of a choice window ([`Self::assist_choice_drag`]): the tap
    /// assist is on, variable 73 is 0 (the finger is not the mouse), a choice window is open and
    /// no `\!` hold is above it.
    fn choice_drag_applies(&self) -> bool {
        self.tap_assist
            && self.text_entry.is_none()
            && self.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 0
            && self.events.interpreter.choices().is_some()
            && !self.message_awaits_confirm()
    }

    /// Whether a script screen (a menu, a shop, a battle select) is waiting
    /// for the basic keys: the touch navigation mode is on
    /// ([`Self::touch_navigation`]) and the main event is running a read of
    /// the basic keys (command 123, a poll or a wait), with no message or
    /// choice window open. A read in a parallel event never counts, so the
    /// map where the hero walks is not a script screen.
    ///
    /// An `EASYWolf` host rule, not Game.exe's behaviour.
    pub fn script_ui_active(&self) -> bool {
        self.touch_navigation && self.text_entry.is_none() && waits_for_basic_keys(&self.events)
    }

    /// A tap at `at` on a script screen. An `EASYWolf` host rule, not Game.exe's behaviour.
    ///
    /// With [`Self::probe_taps`] off it is Confirm. With it on:
    /// - inside the cursor's rectangle: Confirm;
    /// - on another reachable item: the key presses that bring the cursor there, no Confirm;
    /// - on a screen with nothing to choose ([`ProbeFailure::NothingToChoose`]: none of the four
    ///   directions changes any picture, once the screen's own animation is left out), anywhere:
    ///   Confirm. That is how a player confirms a chooser with one member, a list with one item
    ///   or a "press a key" screen. The rule is narrow on purpose: a screen whose cursor the
    ///   probe merely failed to find (a settings screen, an ambiguous or fading cursor) still
    ///   answers a key somehow, so it is not this, and a tap there must not become a Confirm of
    ///   whatever an invisible cursor stands on, a purchase for one;
    /// - anywhere else the probe cannot resolve: nothing, with the reason logged at debug level.
    ///
    /// The cursor positions come from the map of the screen when a drag built it
    /// ([`Self::assist_drag`]), else from a probe run here, in the tick that sees the tap.
    fn tap_script_screen(&mut self, at: (i32, i32)) {
        if !self.probe_taps {
            self.assist_pulse.0 = true;
            return;
        }
        if !self.swipe_queue.is_empty() || self.swipe_gap || self.assist_pulse != (false, false) {
            log::debug!("probe tap at {at:?}: presses are still pending; ignored");
            return;
        }
        if self.touch_map.has_nothing_to_choose(&self.events) {
            self.assist_pulse.0 = true;
            return;
        }
        if self.tap_from_map(at) {
            return;
        }
        let watch = Stopwatch::start();
        let world = MapCollision::new(&self.map, &self.tileset);
        let result = probe_tap_path(
            &self.events,
            &self.player,
            &self.map.events,
            &world,
            at,
            ProbeBudget::default(),
        );
        let spent_us = watch.elapsed_us();
        self.perf.probe_us = spent_us;
        match &result {
            ProbeResult::Found {
                keys,
                cursor,
                reader,
                ..
            } => self.start_path(keys, *cursor, reader.clone()),
            ProbeResult::AlreadyThere { .. } => self.assist_pulse.0 = true,
            ProbeResult::NotFound {
                reason: ProbeFailure::NothingToChoose,
                ..
            } => {
                log::debug!("probe tap at {at:?}: nothing to choose; Confirm");
                self.remember_nothing_to_choose();
                self.assist_pulse.0 = true;
            }
            ProbeResult::NotFound { reason, .. } => {
                log::debug!("probe tap at {at:?}: {reason}; nothing done");
            }
        }
        self.probe_log.record(result, spent_us);
    }

    /// Keeps, for the screen shown, that it has nothing to choose, unless a map of it is being
    /// built (the building would have found a cursor).
    fn remember_nothing_to_choose(&mut self) {
        if !matches!(self.touch_map, TouchMap::Building { .. }) {
            self.touch_map = TouchMap::NothingToChoose {
                screen: ScreenSignature::of(&self.events),
            };
        }
    }

    /// A tap resolved with the map of the screen, if one is ready. True when the tap is dealt
    /// with: a Confirm, a path started, or nothing because no item holds it.
    fn tap_from_map(&mut self, at: (i32, i32)) -> bool {
        let Some(map) = self.touch_map.ready_for(&self.events) else {
            return false;
        };
        let Some(here) = map
            .reader()
            .read(&self.events)
            .and_then(|seat| map.index_of(seat.cursor))
        else {
            return false;
        };
        let Some(target) = map.node_at(at) else {
            log::debug!("tap at {at:?}: outside every reachable item; nothing done");
            return true;
        };
        if target == here {
            self.assist_pulse.0 = true;
            return true;
        }
        let Some(keys) = map.path(here, target) else {
            log::debug!("tap at {at:?}: no key path to the item; nothing done");
            return true;
        };
        let (cursor, reader) = (map.seat(target).cursor, map.reader().clone());
        self.start_path(&keys, cursor, reader);
        true
    }

    /// Presses `keys` on the real game, one at a time at the probe's pace, to leave the cursor
    /// on `cursor`: one haptic tick, no Confirm.
    fn start_path(
        &mut self,
        keys: &[Swipe],
        cursor: crate::probe::ProbeCursor,
        reader: crate::probe::CursorReader,
    ) {
        self.probe_replay = ProbeReplay::start(keys, cursor, reader);
        self.replay_sounds.clear();
        if let Some(&first) = keys.first() {
            self.swipe_queue.push_back(first);
            self.haptics += 1;
        }
    }

    /// What the probes did so far.
    pub fn probe_log(&self) -> &ProbeLog {
        &self.probe_log
    }

    /// Whether the presses of a probe found are still being pressed.
    pub fn is_probe_replaying(&self) -> bool {
        self.probe_replay.is_some()
    }

    /// How many haptic ticks happened since the last call: one per swipe press queued, per
    /// selection a drag moved to another item, and per tap that moved the cursor. None for a
    /// Confirm, a tap that did nothing, or a tap that is a walk. A front end with a vibrator
    /// buzzes shortly for each; the others ignore the count.
    ///
    /// An `EASYWolf` host output, not Game.exe's behaviour.
    pub fn take_haptics(&mut self) -> u32 {
        std::mem::take(&mut self.haptics)
    }

    /// After a tick: presses the next key of a path once the screen has settled from the last.
    /// `pressed` is whether a swipe press went into this tick. The pace is the probe's own (a
    /// press, then the screen held still), so the real run follows the clone's.
    fn advance_probe_replay(&mut self, pressed: bool) {
        let Some(mut replay) = self.probe_replay.take() else {
            return;
        };
        if !self.events.is_busy() || self.events.interpreter.has_prompt() {
            log::debug!("probe path: the screen went away");
            return;
        }
        match replay.after_tick(&self.events, pressed) {
            crate::probe::ReplayStep::Wait => {}
            crate::probe::ReplayStep::Press(key) => self.swipe_queue.push_back(key),
            crate::probe::ReplayStep::Done => {
                let landed = replay.landed(&self.events);
                if !landed {
                    // Stop and do nothing more: no key, no Confirm, and a drag presses and
                    // snaps no more until the finger is lifted.
                    log::debug!(
                        "probe path: the cursor is not at {:?}; stopped",
                        replay.cursor().at
                    );
                    self.swipe_queue.clear();
                    self.swipe_gap = false;
                    if matches!(self.drag, DragMode::Select | DragMode::Waiting) {
                        self.drag = DragMode::Ignored;
                    }
                }
                self.probe_log.note_replay(landed);
                return;
            }
        }
        self.probe_replay = Some(replay);
    }

    /// Reads a drag of the touch screen as direction presses, for a script screen waiting for
    /// the basic keys. True when presses were queued; outside such a screen the drag is dropped,
    /// so a drag on the map does nothing new. Each press is one tick of the direction, which
    /// goes through the same input as the pad buttons, so the game's own key rules apply.
    ///
    /// An `EASYWolf` host option, not Game.exe's behaviour.
    pub fn assist_swipes(&mut self, swipes: &[Swipe]) -> bool {
        if swipes.is_empty() || !self.script_ui_active() {
            return false;
        }
        self.swipe_queue.extend(swipes);
        self.haptics += u32::try_from(swipes.len()).unwrap_or(u32::MAX);
        true
    }

    /// Reads the finger dragging on the game, after every move and every lift; true when it
    /// pressed or started something. An `EASYWolf` host option, not Game.exe's behaviour.
    ///
    /// On a script screen waiting for the basic keys, with [`Self::probe_taps`] on, the highlight
    /// follows the finger, anywhere on the screen. A map of the screen's cursor positions is
    /// built on a copy of the game from the drag's first move (a few probes a tick), and then, as
    /// the finger moves:
    /// - over an item's rectangle the selection snaps to that item: the key path from where the
    ///   cursor stands is pressed (never while the path before is still being pressed);
    /// - outside every rectangle (the part of the screen with no row, or beyond the first or the
    ///   last row) nothing is pressed: the distance a finger travels in empty space is no
    ///   direction key, so a thumb resting beside a menu does not scroll it;
    /// - a finger that enters a rectangle again snaps to its item.
    ///
    /// Lifting the finger leaves the selection where it is; there is no Confirm.
    ///
    /// The mouse drags the same with its left button down. With no button down it hovers
    /// ([`PointerInput::hover_point`]): over an item of the map the selection snaps to it,
    /// outside the items nothing is pressed, and a click then lands on the item the hover chose.
    ///
    /// With no map (the screen has no cursor the probe can follow) or a screen with nothing to
    /// choose ([`ProbeFailure::NothingToChoose`]) the drag presses nothing and gives no haptic
    /// tick. With [`Self::probe_taps`] off the drag is the stepped swipe of the touch navigation
    /// ([`Self::touch_navigation`]). Outside a script screen the drag is dropped.
    ///
    /// On a choice window (not a script screen) with the tap assist on, system variable 73 equal
    /// to 0 and no `\!` hold above it, a single finger's drag moves the cursor and never
    /// confirms ([`Self::assist_choice_drag`]):
    /// - over a row (the hit test the tap uses) the cursor goes to that row, with no cursor
    ///   sound, as a hover, and the distance counts from there. A finger or a mouse button
    ///   going down on a row moves the cursor there at once, before it has dragged a tap's slop,
    ///   and the mouse hovering with no button does too (without a haptic tick);
    /// - outside every row (above, below or beside the window) nothing is pressed;
    /// - one haptic tick per cursor change, none for a drag that changes nothing;
    /// - lifting leaves the cursor where it is, with no Confirm: a drifted finger makes no tap.
    ///
    /// With the tap assist off or variable 73 equal to 1 (the finger is the mouse and the window
    /// hovers natively), during a `\!` hold, with a message and no window, or on the map, the
    /// drag is dropped as before.
    pub fn assist_drag(&mut self, pointer: &mut PointerInput) -> bool {
        let step = pointer.swipe_step();
        if self.choice_drag_applies() {
            return self.assist_choice_drag(pointer, step);
        }
        if !self.script_ui_active() {
            // The game is between two reads of the keys, handling a press the drag or the
            // hover made: it goes on, its map and the travel of the finger are kept for as long
            // as the screen is the same one.
            let same_screen = matches!(
                self.drag,
                DragMode::Select | DragMode::Waiting | DragMode::Ignored
            ) && self.touch_map.screen()
                == Some(&ScreenSignature::of(&self.events));
            let dragging = pointer.dragging();
            match dragging
                .or_else(|| pointer.hover_point())
                .filter(|_| same_screen)
            {
                Some(at) => {
                    self.drag_at = Some(at);
                    pointer.take_swipes(step);
                }
                None => {
                    pointer.take_swipes(step);
                    self.drag = DragMode::Idle;
                    self.drag_at = None;
                }
            }
            return false;
        }
        let drag_at = pointer.dragging().filter(|_| self.probe_taps);
        let hover_at = pointer.hover_point().filter(|_| self.probe_taps);
        let Some(at) = drag_at else {
            let Some(at) = hover_at else {
                // Not a drag (a click or tap in the making, a lift), or the stepped swipe is all
                // there is.
                self.drag = DragMode::Idle;
                self.drag_at = None;
                let swipes = pointer.take_swipes(step);
                return self.assist_swipes(&swipes);
            };
            return self.assist_hover(pointer, step, at);
        };
        self.drag_at = Some(at);
        if self.drag == DragMode::Idle {
            self.begin_drag();
        }
        match self.drag {
            DragMode::Select => {
                // Read by place: over an item the selection snaps to it, and the distance counts
                // from here. Outside every item nothing is pressed.
                pointer.restart_swipes();
                self.touch_map
                    .ready_for(&self.events)
                    .is_some_and(|map| map.node_at(at).is_some())
            }
            // The travel of the finger is no direction key: a screen with nothing to choose, a
            // map that is still being built or one that could not be built is not stepped.
            DragMode::Ignored | DragMode::Waiting => {
                pointer.take_swipes(step);
                false
            }
            DragMode::Idle => false,
        }
    }

    /// The mouse hovers over a script screen (an `EASYWolf` host rule): the screen's map is built
    /// as for a drag, and over an item the selection snaps to it ([`Self::drive_drag_select`]).
    /// Nothing is stepped by distance, hovering outside the items presses nothing. True when the
    /// pointer is over an item of a map that is ready.
    fn assist_hover(&mut self, pointer: &mut PointerInput, step: i32, at: (i32, i32)) -> bool {
        // Steps of a drag that ended are not hover's.
        pointer.take_swipes(step);
        self.drag_at = Some(at);
        if self.drag == DragMode::Idle {
            if self.probe_cooling_down() {
                return false;
            }
            self.begin_drag();
        }
        if self.drag != DragMode::Select {
            return false;
        }
        self.touch_map
            .ready_for(&self.events)
            .is_some_and(|map| map.node_at(at).is_some())
    }

    /// The finger or mouse on a choice window: it moves the cursor and never confirms.
    /// The cursor goes where the finger lands or the mouse hovers (a finger or a button down is
    /// a haptic tick, a hover is silent) and follows it from row to row; outside the rows nothing
    /// is pressed. A press that slides to another row is no tap any more: lifting leaves that row
    /// selected. True when the cursor moved.
    fn assist_choice_drag(&mut self, pointer: &mut PointerInput, step: i32) -> bool {
        self.drag = DragMode::Idle;
        self.drag_at = None;
        let dragging = pointer.dragging();
        let touching = pointer.touch_point();
        let Some(at) = dragging.or(touching).or_else(|| pointer.hover_point()) else {
            // A lift, a long press, a mouse off the game: nothing to follow; the travel counts
            // from here.
            self.choice_touch_row = None;
            pointer.take_swipes(step);
            return false;
        };
        let settings = ChoiceHitSettings::of(&self.events.world.variables);
        let row = self
            .choice_hit_layout()
            .and_then(|layout| layout.option_at(at, settings));
        if touching.is_none() {
            self.choice_touch_row = None;
        } else {
            match self.choice_touch_row {
                None => self.choice_touch_row = Some(row),
                Some(landed) if row.is_some() && row != landed => {
                    pointer.cancel_tap();
                    self.choice_touch_row = Some(row);
                }
                Some(_) => {}
            }
        }
        if let Some(option) = row {
            // Read by place: the cursor goes to the row, as a hover, and the distance counts
            // again from where the finger leaves it.
            pointer.restart_swipes();
            let before = self
                .events
                .interpreter
                .choices()
                .map(|prompt| prompt.cursor);
            if before == Some(option) || !self.events.interpreter.set_choice_cursor(option) {
                return false;
            }
            if touching.is_some() {
                self.haptics += 1;
            }
            return true;
        }
        // Outside the rows the travel of the finger presses nothing: a thumb moving in empty space
        // does not scroll the window.
        pointer.take_swipes(step);
        false
    }

    /// A drag starts on a script screen: picks how it is read, building the map if there is none.
    fn begin_drag(&mut self) {
        // The player has taken over from a path a tap started.
        self.probe_replay = None;
        let screen = ScreenSignature::of(&self.events);
        let known = self.touch_map.screen() == Some(&screen);
        self.drag = match &self.touch_map {
            TouchMap::Ready { .. } if known => DragMode::Select,
            TouchMap::Failed { .. } if known => DragMode::Ignored,
            TouchMap::NothingToChoose { .. } if known => DragMode::Ignored,
            TouchMap::Building { .. } if known => DragMode::Waiting,
            _ => {
                let world = MapCollision::new(&self.map, &self.tileset);
                match Explorer::start(
                    &self.events,
                    &self.player,
                    &self.map.events,
                    &world,
                    None,
                    ProbeBudget::for_map(),
                ) {
                    Ok(explorer) => {
                        self.touch_map = TouchMap::Building {
                            screen,
                            explorer: Box::new(explorer),
                        };
                        DragMode::Waiting
                    }
                    Err(failure) if failure.reason == ProbeFailure::NothingToChoose => {
                        log::debug!("drag: nothing to choose; the drag is ignored");
                        self.touch_map = TouchMap::NothingToChoose { screen };
                        DragMode::Ignored
                    }
                    Err(failure) => {
                        log::debug!("drag: no map ({}); the drag is ignored", failure.reason);
                        self.touch_map = TouchMap::Failed { screen };
                        self.note_failed_probe();
                        DragMode::Ignored
                    }
                }
            }
        };
    }

    /// The probe of the running screen's map failed: a hover leaves the screen alone for a while
    /// ([`FAILED_PROBE_COOLDOWN_TICKS`]).
    fn note_failed_probe(&mut self) {
        self.failed_probe_root = Some((
            self.events.interpreter.root_common_event(),
            FAILED_PROBE_COOLDOWN_TICKS,
        ));
    }

    /// Whether a hover must not start a probe now: the last one failed on this very screen's
    /// common event a moment ago, and no map is held for the screen shown.
    fn probe_cooling_down(&self) -> bool {
        self.failed_probe_root
            .is_some_and(|(root, _)| root == self.events.interpreter.root_common_event())
            && matches!(self.touch_map, TouchMap::None | TouchMap::Failed { .. })
    }

    /// After a tick: a few more probes of the map being built, within a share of the frame. The
    /// map is dropped once the screen's pictures change in kind.
    fn advance_touch_map(&mut self) {
        let root = self.events.interpreter.root_common_event();
        if let Some((failed_root, remaining)) = &mut self.failed_probe_root {
            if *failed_root != root || *remaining <= 1 {
                self.failed_probe_root = None;
            } else {
                *remaining -= 1;
            }
        }
        let stale = self
            .touch_map
            .screen()
            .is_some_and(|screen| *screen != ScreenSignature::of(&self.events));
        // Only a change of the screen drops the map: between two reads of the keys the game is
        // busy with a press, and the screen is the same.
        if stale {
            self.touch_map = TouchMap::None;
            self.drag = DragMode::Idle;
            return;
        }
        let TouchMap::Building { screen, explorer } = &mut self.touch_map else {
            return;
        };
        let watch = Stopwatch::start();
        let world = MapCollision::new(&self.map, &self.tileset);
        let mut outcome = Explored::More;
        for _ in 0..MAP_PROBES_PER_TICK {
            outcome = explorer.step(&self.map.events, &world, 1);
            let over_time = watch
                .elapsed_us()
                .is_some_and(|us| us >= MAP_TICK_BUDGET_US);
            if outcome != Explored::More || over_time {
                break;
            }
        }
        let screen = screen.clone();
        let ready = match outcome {
            Explored::Complete => true,
            Explored::More => return,
            Explored::OutOfBudget | Explored::Found(_) => false,
        };
        let TouchMap::Building { explorer, .. } =
            std::mem::replace(&mut self.touch_map, TouchMap::None)
        else {
            return;
        };
        let map = explorer.into_map();
        log::debug!(
            "drag map: {} positions, {} probes, {} ticks, complete {}",
            map.len(),
            map.probes,
            map.ticks,
            ready && map.is_complete()
        );
        if ready && map.is_complete() {
            self.touch_map = TouchMap::Ready {
                screen,
                map: Box::new(map),
            };
            if self.drag == DragMode::Waiting {
                self.drag = DragMode::Select;
            }
        } else {
            self.touch_map = TouchMap::Failed { screen };
            self.note_failed_probe();
            if self.drag == DragMode::Waiting {
                self.drag = DragMode::Ignored;
            }
        }
    }

    /// After a tick, while a drag selects: when the finger is on an item other than the one the
    /// cursor stands on, and the presses before are all made and the screen has settled, queues
    /// the key path to it. The cursor is read from the real game, so the next path starts from
    /// where it really is.
    fn drive_drag_select(&mut self) {
        if self.drag != DragMode::Select
            || self.probe_replay.is_some()
            || !self.swipe_queue.is_empty()
            || self.swipe_gap
        {
            return;
        }
        let Some(at) = self.drag_at else {
            return;
        };
        let Some(map) = self.touch_map.ready_for(&self.events) else {
            return;
        };
        let Some(target) = map.node_at(at) else {
            return;
        };
        let Some(here) = map
            .reader()
            .read(&self.events)
            .and_then(|seat| map.index_of(seat.cursor))
        else {
            return;
        };
        if here == target {
            return;
        }
        let Some(keys) = map.path(here, target) else {
            return;
        };
        let (cursor, reader) = (map.seat(target).cursor, map.reader().clone());
        self.start_path(&keys, cursor, reader);
    }

    /// Whether a script screen is still up although it reads no key this tick: the main event
    /// runs, with no text entry and no window open.
    fn script_screen_alive(&self) -> bool {
        self.touch_navigation
            && self.text_entry.is_none()
            && self.events.is_busy()
            && !self.events.interpreter.has_prompt()
    }

    /// The swipe press for this tick, if any: one per two ticks, and none once the script screen
    /// has gone (a press on the map would walk).
    ///
    /// A script screen is often busy for a tick or two after a press, moving its cursor, and reads
    /// no key then ([`Self::script_ui_active`] is false): the presses queued wait for it to read
    /// the keys again instead of being dropped, so a drag that made several at once is pressed in
    /// full. They go once the screen is gone (the event ended, a window opened), or after
    /// [`SWIPE_PATIENCE`] ticks of waiting for a screen that reads no key (a cut scene).
    fn next_swipe_press(&mut self) -> Option<Swipe> {
        if !self.script_ui_active() {
            self.swipe_stall += 1;
            if !self.script_screen_alive() || self.swipe_stall > SWIPE_PATIENCE {
                self.swipe_queue.clear();
                self.swipe_gap = false;
            }
            return None;
        }
        self.swipe_stall = 0;
        if std::mem::take(&mut self.swipe_gap) {
            return None;
        }
        let swipe = self.swipe_queue.pop_front()?;
        self.swipe_gap = true;
        Some(swipe)
    }

    /// The open choice window's rows as the mouse hits them, laid out as
    /// [`Self::render_windows`] draws them; `None` without a prompt.
    fn choice_hit_layout(&self) -> Option<ChoiceHitLayout> {
        let prompt = self.events.interpreter.choices()?;
        let scale = self.window_scale();
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        let mut fonts = self.fonts.borrow_mut();
        fonts.set_base_size(base_size);
        let screen = (
            self.framebuffer.width.saturating_mul(scale),
            self.framebuffer.height.saturating_mul(scale),
        );
        ChoiceLayout::scaled(
            &fonts,
            screen,
            &prompt.options,
            prompt.cursor,
            self.choice_placement().scaled(scale),
            scale,
        )
        .map(|layout| layout.hit_layout(scale))
    }

    /// Where the message text starts: system variables 1 and 2.
    fn message_origin(&self) -> MessageOrigin {
        MessageOrigin {
            x: self.system_var(SYSTEM_MESSAGE_WINDOW_X),
            y: self.system_var(SYSTEM_MESSAGE_WINDOW_Y),
        }
    }

    /// The continue icon drawn this frame: system variables 2, 5 and 6.
    fn continue_look(&self) -> ContinueLook {
        ContinueLook {
            placement: ContinueIconPlacement {
                window_y: self.system_var(SYSTEM_MESSAGE_WINDOW_Y),
                x: self.system_var(SYSTEM_CONTINUE_ICON_X),
                y: self.system_var(SYSTEM_CONTINUE_ICON_Y),
            },
            frame: self.continue_icon.frame(self.window_skin.pause_frames),
        }
    }

    /// The files the map on screen refers to: where it transfers to and
    /// which character sheets, pictures and sounds its events use (see
    /// [`wolf_core::extract_scene_dependencies`]). A streaming host fetches
    /// them ahead of the player.
    pub fn current_scene_dependencies(&self) -> wolf_core::SceneDependencies {
        wolf_core::extract_scene_dependencies(&self.map)
    }

    /// Moves the player to tile `(x, y)` on map `map_id`, loading the map
    /// with its tileset and images from [`Self::files`]. On error nothing
    /// changes.
    ///
    /// A map still being fetched is an error ([`TransferError::PendingHydration`]),
    /// as a missing one is: [`Self::transfer_to`] waits for it, and so do the
    /// transfers of command 220 (loading a save) and 174 (back to the title),
    /// which are made through it.
    pub fn transfer(&mut self, map_id: u32, x: i32, y: i32) -> Result<(), TransferError> {
        self.load_transfer(map_id, HalfPoint::of_tile(x, y))
    }

    /// [`Self::transfer`] to `at`, in half tiles (command 130). When
    /// the map is in the archive of a streamed game and not fetched yet, the
    /// transfer is kept ([`Self::pending_transfer`]) and the game holds still
    /// until [`Self::resume_pending_transfer`] finds the map.
    pub fn transfer_to(&mut self, map_id: u32, at: HalfPoint) -> Result<(), TransferError> {
        // The pulse marks a tile of the map left.
        self.tap_ring = None;
        let result = self.load_transfer(map_id, at);
        if let Err(TransferError::PendingHydration { map_id }) = result {
            self.pending_transfer = Some(PendingTransfer {
                target_map_id: map_id,
                at,
            });
        }
        result
    }

    /// The transfer waiting for its map, if any.
    pub fn pending_transfer(&self) -> Option<PendingTransfer> {
        self.pending_transfer
    }

    /// Carries out the pending transfer if its map can be read now. `Ok(true)`
    /// when it moved, `Ok(false)` when there is none or the map is still on
    /// its way.
    ///
    /// # Errors
    ///
    /// The map arrived and cannot be used (it does not parse, or the hero's
    /// position is outside it); the transfer is dropped, as a skipped one is.
    pub fn resume_pending_transfer(&mut self) -> Result<bool, TransferError> {
        let Some(pending) = self.pending_transfer else {
            return Ok(false);
        };
        match self.load_transfer(pending.target_map_id, pending.at) {
            Ok(()) => {
                self.pending_transfer = None;
                self.finish_pending(true);
                Ok(true)
            }
            Err(TransferError::PendingHydration { .. }) => Ok(false),
            Err(error) => {
                self.pending_transfer = None;
                self.finish_pending(false);
                Err(error)
            }
        }
    }

    /// Drops the pending transfer, as if the map were missing: the game goes
    /// on where it is.
    pub fn cancel_pending_transfer(&mut self) {
        if self.pending_transfer.take().is_some() {
            self.finish_pending(false);
        }
    }

    /// Does what the pending transfer left for after it, if anything.
    fn finish_pending(&mut self, moved: bool) {
        if let Some(follow_up) = self.pending_follow_up.take() {
            self.finish_transfer(follow_up, moved);
        }
    }

    fn load_transfer(&mut self, map_id: u32, at: HalfPoint) -> Result<(), TransferError> {
        // A tap walk aims at a tile of the map left (an EASYWolf host rule).
        self.cancel_tap_to_walk();
        let (x, y) = (at.x.div_euclid(2), at.y.div_euclid(2));
        if map_id == self.events.map_id {
            return self.transfer_within_map(at);
        }
        let files = self
            .files
            .as_deref()
            .ok_or(TransferError::NoDataDirectory)?;
        let Some(map) = AssetLoader::load_map_by_id(files, map_id) else {
            let pending = AssetLoader::map_file_candidates(files, map_id)
                .iter()
                .any(|path| files.is_pending(path));
            return Err(if pending {
                TransferError::PendingHydration { map_id }
            } else {
                TransferError::MapNotFound { map_id }
            });
        };
        if !tile_inside(x, map.width) || !tile_inside(y, map.height) {
            return Err(TransferError::OutOfBounds { map_id, x, y });
        }
        let MapAssets {
            tileset,
            base_texture,
            autotile_textures,
            event_textures,
        } = AssetLoader::load_map_assets(files, &map, self.tile_size, &mut Vec::new());
        self.map = map;
        self.tileset = tileset;
        self.base_texture = base_texture;
        self.autotile_textures = autotile_textures;
        self.event_textures = event_textures;
        self.watch_event_sheets();
        self.events.map_id = map_id;
        self.events.refresh_map_loop();
        self.events.reset_actors(&self.map.events);
        self.change_bgm(map_id);
        self.change_panorama(map_id);
        self.player.warp_to(at);
        self.update_camera();
        Ok(())
    }

    /// A transfer to the map already loaded: no reload,
    /// no actor reset, the pictures stay. The hero is placed, the camera
    /// recentred on it (a locked one too), and one map update runs. The party
    /// has no followers to re-seat yet.
    fn transfer_within_map(&mut self, at: HalfPoint) -> Result<(), TransferError> {
        let (x, y) = (at.x.div_euclid(2), at.y.div_euclid(2));
        if !tile_inside(x, self.map.width) || !tile_inside(y, self.map.height) {
            return Err(TransferError::OutOfBounds {
                map_id: self.events.map_id,
                x,
                y,
            });
        }
        self.player.warp_to(at);
        self.events.update_map(&self.map.events);
        self.recenter_camera();
        Ok(())
    }

    /// Pins a locked camera on the hero again, after a transfer.
    fn recenter_camera(&mut self) {
        self.follow_hero();
        let followed = (self.camera.x, self.camera.y);
        self.events.world.screen_scroll.recenter(followed);
        self.update_camera();
    }

    /// Notes a defect at the hero's tile on the current map: warns of it,
    /// keeps it in [`Self::faults`] and, with an [`Self::error_log_path`],
    /// appends a line to that file. A log that cannot be written is
    /// reported on the warning sink once and then left alone.
    pub fn record_fault(&mut self, category: FaultCategory, message: impl Into<String>) {
        let fault = EngineFault {
            tick: self.tick_count,
            map_id: self.events.map_id,
            tile: (self.player.tile_x, self.player.tile_y),
            category,
            message: message.into(),
        };
        (self.warn)(&fault.message);
        if let Some(path) = self.error_log_path.clone() {
            let line = fault.log_line(&log_timestamp());
            let written = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| writeln!(file, "{line}"));
            if let Err(error) = written {
                self.error_log_path = None;
                (self.warn)(&format!(
                    "error log {} not written: {error}",
                    path.display()
                ));
            }
        }
        self.faults.push(fault);
    }

    /// Every defect met so far, oldest first.
    pub fn faults(&self) -> &[EngineFault] {
        &self.faults
    }

    /// Sends the warnings to `sink` instead of stderr (the browser's
    /// console, where stderr is discarded).
    pub fn set_warning_sink(&mut self, sink: WarningSink) {
        self.warn = sink;
    }

    /// Installs `audio` and starts the current map's music on it.
    pub fn set_audio(&mut self, audio: Box<dyn AudioEngine>) {
        self.audio = audio;
        if let Some(bgm) = self.mixer.bgm() {
            self.audio.play_bgm(bgm);
        }
    }

    /// Installs `files` as the save files commands 220..222 use. The strings
    /// of a Game.exe save are read in the game's text encoding, the one
    /// `Game.dat` selects.
    pub fn set_save_files(&mut self, files: Rc<dyn SaveFiles>) {
        self.events.world.saves = self.saves_in(files);
    }

    /// The saves in `files`, in the game's text encoding and, when the game's
    /// build is one whose saves are decoded, written as Game.exe saves.
    fn saves_in(&self, files: Rc<dyn SaveFiles>) -> Saves {
        Saves::new(files)
            .with_encoding(self.events.world.text_encoding)
            .with_native_magic(self.start.system_info.native_save_magic)
            .with_title(&self.start.title)
    }

    /// Installs the game folder (the parent of `Data`; event paths read
    /// `Data/...`): save files for commands 220..222 and command 122's text
    /// files. Without one, saves and text files are missing.
    pub fn set_game_folder<F: SaveFiles + StringHost + 'static>(&mut self, folder: Rc<F>) {
        self.events.world.strings = StringServices::new(folder.clone());
        self.events.world.saves = self.saves_in(folder);
    }

    /// Loads the fonts the game names: the game's own, then the host's
    /// (see [`crate::fonts`]).
    fn assign_fonts(&mut self) {
        assign_fonts(
            &mut self.fonts.borrow_mut(),
            &self.font_names,
            &self.game_fonts,
            self.system_fonts.as_ref(),
        );
    }

    /// Makes the host's installed fonts available to the game: slots whose
    /// family the game folder does not hold are looked up among them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_system_fonts(&mut self) {
        self.system_fonts = Some(FontLibrary::system());
        self.assign_fonts();
    }

    /// Adds font files found outside the `Data` folder (the game folder's
    /// own) to the game's fonts and loads the families the game names from
    /// them.
    pub fn add_game_fonts(&mut self, fonts: impl IntoIterator<Item = Vec<u8>>) {
        for bytes in fonts {
            self.game_fonts.add_font_data(bytes);
        }
        self.assign_fonts();
    }

    /// Loads the TrueType or OpenType font in `bytes` into font `slot`
    /// (`0..=3`: the primary font and the sub-fonts `\font[1..=3]`),
    /// replacing what the lookup of the game's families put there. A font
    /// that does not parse is ignored with a warning.
    pub fn set_font(&mut self, slot: usize, bytes: &[u8]) {
        let loaded = self.fonts.borrow_mut().load_font_bytes(slot, bytes);
        if let Err(error) = loaded {
            (self.warn)(&format!("font slot {slot} not loaded: {error}"));
        }
    }

    /// The font family `Game.dat` names for `slot` (`0..=3`); empty when it
    /// names none.
    pub fn font_name(&self, slot: usize) -> &str {
        self.font_names.get(slot).map_or("", String::as_str)
    }

    /// The face the primary font gets at `lf_weight` (GDI's `lfWeight`, system
    /// variable 125 times 100; the engine loads it at
    /// `DEFAULT_UI_FONT_WEIGHT`), from the game's fonts and then the host's.
    pub fn primary_face_at(&self, lf_weight: u16) -> Option<FontFace> {
        primary_face(
            self.font_name(0),
            &self.game_fonts,
            self.system_fonts.as_ref(),
            fontdb::Weight(lf_weight),
        )
    }

    /// The picture files that failed to load.
    pub fn missing_pictures(&self) -> &HashSet<String> {
        &self.missing_pictures
    }

    /// The character sheets that failed to load.
    pub fn missing_sprites(&self) -> &HashSet<String> {
        &self.missing_sprites
    }

    /// The icons and text images that failed to load.
    pub fn missing_images(&self) -> &HashSet<InlineImage> {
        &self.missing_images
    }

    /// Gives the play time (system variables 28 to 31) the host's monotonic clock and starts
    /// counting from now. Without a clock, variables 29 to 31 stay as they are.
    pub fn set_clock(&mut self, clock: Rc<dyn MonotonicClock>) {
        self.play_time.start(clock.now_ms());
        self.clock = Some(clock);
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

    /// Switches to map `map_id`'s panorama.
    fn change_panorama(&mut self, map_id: u32) {
        let change = map_panorama(&self.events.world.databases, map_id);
        self.apply_panorama(change);
    }

    /// Applies what [`map_panorama`] read: `Some(None)` clears the
    /// panorama, `None` keeps the current one, and a panorama other than
    /// the current one is loaded and restarts its scroll.
    fn apply_panorama(&mut self, change: Option<Option<MapPanoramaSpec>>) {
        let Some(change) = change else {
            return;
        };
        let Some(spec) = change else {
            self.panorama_spec = None;
            self.panorama_texture = None;
            return;
        };
        if self.panorama_spec.as_ref() == Some(&spec) {
            return;
        }
        let texture = self
            .files
            .as_deref()
            .and_then(|files| load_picture_texture(files, &spec.file));
        if texture.is_none() && self.files.is_some() {
            self.record_fault(
                FaultCategory::MissingImage,
                format!("panorama {:?} not found", spec.file),
            );
        }
        self.panorama_texture = texture;
        self.panorama_accum = (0.0, 0.0);
        self.panorama_spec = Some(spec);
    }

    /// Loads the fog variable 61 names when it changed, then scrolls it a
    /// tick.
    fn update_fog(&mut self) {
        let world = &mut self.events.world;
        if let Some(load) = self.fog.sync(&mut world.variables, &world.databases) {
            self.load_fog(load);
        }
        // The camera's pixels; the fog's camera term is in 1/8 pixel.
        #[allow(clippy::cast_possible_truncation)]
        let camera = (self.camera.x as i32, self.camera.y as i32);
        self.fog.step(&self.events.world.variables, camera);
    }

    /// Loads the image the fog layer asked for. A missing image, a row the
    /// list does not have and an image not larger than the screen are
    /// reported once, and the fog is not drawn.
    fn load_fog(&mut self, load: FogLoad) {
        self.fog_texture = None;
        let file = match load {
            FogLoad::Clear => return,
            FogLoad::RowMissing(number) => {
                self.record_fault(
                    FaultCategory::MissingImage,
                    format!("changed to fog image {number}, but picture cannot be found!"),
                );
                return;
            }
            FogLoad::Image(file) => file,
        };
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let Some(texture) = load_picture_texture(files, &file) else {
            self.record_fault(
                FaultCategory::MissingImage,
                format!("fog {file:?} not found"),
            );
            return;
        };
        let screen = (self.framebuffer.width, self.framebuffer.height);
        if self
            .fog
            .image_ready((texture.width, texture.height), screen)
            .is_err()
        {
            self.record_fault(
                FaultCategory::MissingImage,
                format!(
                    "fog {file:?} is not larger than one screen! > W{} H{} (need above {}x{})",
                    texture.width, texture.height, screen.0, screen.1
                ),
            );
            return;
        }
        self.fog_texture = Some(texture);
    }

    /// How the fog is blended: variable 64's mode and the alpha variable
    /// 65 gives.
    fn fog_blend(&self) -> (FogBlend, u8) {
        (
            FogBlend::from_variable(self.system_var(SYSTEM_FOG_BLEND)),
            fog_alpha(self.system_var(SYSTEM_FOG_OPACITY), FOG_SCREEN_DARKENING),
        )
    }

    /// Switches to map `map_id`'s music unless it is already playing; a
    /// map that names no music keeps the current track.
    fn change_bgm(&mut self, map_id: u32) {
        let Some(bgm) = self.events.world.start_map_bgm(map_id) else {
            return;
        };
        if self.mixer.bgm() != Some(&bgm) {
            self.mixer.play_bgm_now(self.audio.as_ref(), bgm);
        }
    }

    /// Draws the windows at [`HIGH_RES_UI_SCALE`] times the scene's size
    /// when the game is no larger than 320 x 240: `Game.exe` blits the
    /// 320 x 240 scene 2x to its 640 x 480 back buffer and
    /// draws the message and choice windows and their text there, at the
    /// window's resolution, so 16-pixel text stays 16 pixels
    /// instead of becoming 32 blocky ones. Larger games keep one scale.
    pub fn use_high_res_ui(&mut self) {
        let small = self.framebuffer.width <= SMALL_GAME_WIDTH
            && self.framebuffer.height <= SMALL_GAME_HEIGHT;
        self.set_ui_scale(if small { HIGH_RES_UI_SCALE } else { 1 });
    }

    /// Draws the windows `scale` times larger than the scene (at least 1);
    /// [`Self::presentation`] is the frame to show.
    pub fn set_ui_scale(&mut self, scale: u32) {
        let scale = scale.max(1);
        if scale != self.ui_scale {
            // The frame shown is another one, rendered or not.
            self.frame_generation = self.frame_generation.wrapping_add(1);
        }
        self.ui_scale = scale;
    }

    /// Turns "Extend Map" on for a screen of shape `aspect` (width over height), or off with `None`.
    /// While on, a screen wider or taller than the game's draws more of the map around the game's
    /// frame: see [`Self::extended_frame`].
    pub fn set_extend_aspect(&mut self, aspect: Option<f32>) {
        let aspect = aspect.filter(|aspect| aspect.is_finite() && *aspect > 0.0);
        let changed = aspect != self.extend_aspect;
        if changed {
            self.frame_generation = self.frame_generation.wrapping_add(1);
        }
        self.extend_aspect = aspect;
        if self.extend_aspect.is_none() {
            self.extended_scene = None;
        }
        if changed {
            // The camera is clamped to the view the screen shows: follow the hero again.
            self.update_camera();
        }
    }

    /// The frame to show on a screen of the shape given to [`Self::set_extend_aspect`]: the map
    /// scene as far as that shape reaches, and the game's own frame ([`Self::presentation`]:
    /// pictures, windows, the transition) in the middle of it, so nothing but the map grows. `None`
    /// when "Extend Map" is off, the screen has the game's shape, or the frame has no map scene to
    /// extend (a frozen screen, a transition's first run, a zoomed map, which stays inside the
    /// game's frame).
    pub fn extended_frame(&mut self) -> Option<&FrameBuffer> {
        self.extended_scene.as_ref()?;
        self.composite_extended_output();
        if self.ui_scale > 1 {
            Some(&self.extended_output)
        } else {
            self.extended_scene.as_ref()
        }
    }

    /// Enlarges [`Self::extended_scene`] by the UI scale into [`Self::extended_output`] and puts
    /// the game's own frame ([`Self::presentation`]) in its middle; at the scale 1 the scene is
    /// the output, and only the middle is written. [`Self::render`] does this
    /// whenever the scene is extended.
    fn composite_extended_output(&mut self) {
        let factor = self.ui_scale.max(1);
        if factor == 1 {
            // The scene is already at the output's size and holds the margins: the game's frame
            // goes into its middle, and the scene is what is shown.
            if let Some(scene) = self.extended_scene.as_mut() {
                let left = scene.width.saturating_sub(self.framebuffer.width) / 2;
                let top = scene.height.saturating_sub(self.framebuffer.height) / 2;
                scene.copy_from(
                    &self.framebuffer,
                    i32::try_from(left).unwrap_or(i32::MAX),
                    i32::try_from(top).unwrap_or(i32::MAX),
                );
            }
            return;
        }
        // The game's frame in the scene's own pixels: it is drawn over the middle of the output,
        // so only the margins around it are enlarged from the scene.
        let (inner_w, inner_h) = {
            let shown = self.presentation();
            (shown.width / factor, shown.height / factor)
        };
        let Some(scene) = self.extended_scene.as_ref() else {
            return;
        };
        scene.upscale_margins_into(factor, (inner_w, inner_h), &mut self.extended_output);
        // The margin is a whole number of scene pixels ([`Camera2D::extended_size`] extends by an
        // even number), so the game's frame meets the enlarged margins exactly.
        let left = scene.width.saturating_sub(inner_w) / 2 * factor;
        let top = scene.height.saturating_sub(inner_h) / 2 * factor;
        let (left, top) = (
            i32::try_from(left).unwrap_or(i32::MAX),
            i32::try_from(top).unwrap_or(i32::MAX),
        );
        // `shown` borrows `self`; the copy needs the output apart from it.
        let mut output = std::mem::replace(&mut self.extended_output, FrameBuffer::new(0, 0));
        output.copy_from(self.presentation(), left, top);
        self.extended_output = output;
    }

    /// The frame to present: the extended frame when "Extend Map" has one ([`Self::render`]
    /// composes it), else [`Self::presentation`].
    pub fn shown_frame(&self) -> &FrameBuffer {
        match self.extended_scene.as_ref() {
            Some(_) if self.ui_scale > 1 => &self.extended_output,
            Some(scene) => scene,
            None => self.presentation(),
        }
    }

    /// The game's screen in its own pixels: what the pointer's positions and the game's mouse
    /// variables are in.
    pub fn resolution(&self) -> (u32, u32) {
        (self.framebuffer.width, self.framebuffer.height)
    }

    /// The size, in the game's pixels, of the scene [`Self::shown_frame`] shows: the extended
    /// scene's when "Extend Map" has one, else [`Self::resolution`]. The game's screen is in the
    /// middle of it ([`ViewRect::map_extended`](crate::ViewRect::map_extended)).
    pub fn scene_size(&self) -> (u32, u32) {
        self.extended_scene
            .as_ref()
            .map_or_else(|| self.resolution(), |scene| (scene.width, scene.height))
    }

    /// The frame to show: the scene with the windows drawn at their
    /// resolution ([`Self::framebuffer`] itself at scale 1).
    pub fn presentation(&self) -> &FrameBuffer {
        if self.ui_scale > 1 {
            &self.presentation
        } else {
            &self.framebuffer
        }
    }

    /// Composites the current state into [`EngineHost::framebuffer`]: the
    /// map's events as shown by their active page, and the player, which is
    /// drawn over events on its own row, shaken (commands 280 and 290),
    /// zoomed and toned; then the
    /// pictures, in ascending ID; then the screen flash (command 151 bit
    /// 24); then the message and choice windows, if any, on
    /// [`Self::presentation`].
    pub fn render(&mut self) {
        self.sync_text_variables();
        if self.render_scene() {
            self.render_windows();
            self.render_late_pictures();
            if self.extended_scene.is_some() {
                self.composite_extended_output();
            }
        } else {
            // A frozen screen or a transition's first run has no map to extend.
            self.extended_scene = None;
        }
        self.frame_generation = self.frame_generation.wrapping_add(1);
    }

    /// Which frame [`Self::render`] last produced, counting up from a number that is this host's
    /// own and not another's: a front end
    /// that uploaded the frame of this generation (at the size it still has) shows the same pixels
    /// again without uploading them again. Changes too when the frame shown changes without a
    /// render (the UI scale, "Extend Map").
    pub fn frame_generation(&self) -> u64 {
        self.frame_generation
    }

    /// Draws the moving things (the hero, the followers, the map's characters) `alpha` of a tick
    /// further along their step than the last tick left them, and the camera with the hero, for a
    /// front end that presents more often than the game ticks (a 90 or 120 Hz display of a 60 fps
    /// game). `0.0..=1.0`, and the default `0.0` draws the state of the last tick exactly.
    pub fn set_render_alpha(&mut self, alpha: f32) {
        self.render_alpha = if alpha.is_nan() {
            0.0
        } else {
            alpha.clamp(0.0, 1.0)
        };
    }

    /// The fraction of a tick the next [`Self::render`] draws past the last tick.
    pub fn render_alpha(&self) -> f32 {
        self.render_alpha
    }

    /// Sets what the output stream reports of its timing (the overlay's audio delay, the panel's
    /// engine and audio tabs); `None` for a front end whose stream reports nothing.
    pub fn set_audio_telemetry(&mut self, telemetry: Option<AudioTelemetry>) {
        self.audio_telemetry = telemetry;
    }

    /// Notes that a frame was presented at `now` (the clock of [`Self::record_ticks`]), for a front
    /// end that presents between ticks: the overlay then shows the rate of frames shown instead of
    /// the tick rate, so a 120 Hz display reads 120. A front end that presents once per tick need
    /// not call it.
    pub fn record_frame_presented(&mut self, now: Duration) {
        self.last_presented = now;
        // The frame that opens a window starts the count; those after it are counted.
        let Some((start, counted)) = &mut self.present_window else {
            self.present_window = Some((now, 0));
            return;
        };
        *counted = counted.saturating_add(1);
        let elapsed = now.saturating_sub(*start);
        if elapsed >= PERF_WINDOW {
            self.presented_fps = Some(*counted as f32 / elapsed.as_secs_f32());
            self.present_window = Some((now, 0));
        }
    }

    /// Notes that `ticks` simulation ticks took `spent` in all, `now` being
    /// any monotonic clock of the front end, for the overlay's tick time and
    /// frame rate.
    pub fn record_ticks(&mut self, now: Duration, ticks: u32, spent: Duration) {
        if ticks == 0 {
            return;
        }
        // A front end that stopped presenting between ticks shows the tick rate again.
        if self.presented_fps.is_some() && now.saturating_sub(self.last_presented) > PERF_WINDOW {
            self.presented_fps = None;
            self.present_window = None;
        }
        self.perf.tick_us = duration_us(spent) / u64::from(ticks);
        let (start, counted) = self.perf_window.get_or_insert((now, 0));
        *counted = counted.saturating_add(ticks);
        let elapsed = now.saturating_sub(*start);
        if elapsed >= PERF_WINDOW {
            self.perf.fps = *counted as f32 / elapsed.as_secs_f32();
            self.perf_window = Some((now, 0));
        }
    }

    /// Sets what the overlay shows of a streamed game's download; `None`
    /// for a game that is not streamed.
    pub fn set_stream_progress(&mut self, progress: Option<StreamProgress>) {
        self.stream = progress;
    }

    /// Sets the pacing figures the overlay shows under the frame rate, measured
    /// by the front end ([`crate::pacing::PacingStats::hud`]); `None` for a front
    /// end that does not measure them.
    pub fn set_pacing(&mut self, pacing: Option<wolf_render::PacingHud>) {
        self.perf.pacing = pacing;
    }

    /// Notes that drawing the last frame took `spent`.
    pub fn record_draw(&mut self, spent: Duration) {
        self.perf.draw_us = duration_us(spent);
    }

    /// The figures the window-resolution HUD prints ([`wolf_render::overlay::render_hud`]): the
    /// rate the host measures, the time of a tick and of a draw, and with `with_heap` the
    /// resident memory where the platform reports it (reading it costs a system call).
    pub fn overlay_stats(&self, with_heap: bool) -> wolf_render::overlay::HudStats {
        let fps = self.presented_fps.unwrap_or(self.perf.fps);
        wolf_render::overlay::HudStats {
            fps,
            frame_time_ms: if fps > 0.0 { 1000.0 / fps } else { 0.0 },
            tick_time_us: self.perf.tick_us,
            draw_time_us: self.perf.draw_us,
            heap_bytes: if with_heap {
                crate::process_memory::ProcessMemory::current()
                    .and_then(|memory| usize::try_from(memory.rss).ok())
            } else {
                None
            },
            audio_latency_ms: self.audio_telemetry.map(|telemetry| telemetry.latency_ms),
        }
    }

    /// The figures of the overlay's memory line: the process as the kernel reports it (none
    /// where it cannot be read), the decoded pictures against their budget, and the glyphs the
    /// font caches hold.
    fn hud_memory(&self) -> wolf_render::MemoryStats {
        const MIB: f32 = 1024.0 * 1024.0;
        #[allow(clippy::cast_precision_loss)]
        let mib = |bytes: usize| bytes as f32 / MIB;
        let process = crate::process_memory::ProcessMemory::current();
        #[allow(clippy::cast_precision_loss)]
        let process_mib = |bytes: u64| bytes as f32 / MIB;
        wolf_render::MemoryStats {
            vm_rss_mib: process.map(|memory| process_mib(memory.rss)),
            vm_hwm_mib: process.map(|memory| process_mib(memory.hwm)),
            texture_used_mib: mib(self
                .picture_textures
                .values()
                .map(crate::texture_cache::texture_bytes)
                .sum()),
            texture_budget_mib: self.picture_budget.limit().map(mib),
            texture_evictions: self.picture_budget.evictions(),
            glyph_cache_count: self.fonts.borrow().glyph_cache_count(),
        }
    }

    /// Sets the volume sliders and the `SoundFont` the panel's audio tab shows; `None` for a
    /// front end that has none.
    pub fn set_audio_levels(&mut self, levels: Option<AudioLevels>, soundfont: Option<String>) {
        self.audio_levels = levels;
        self.soundfont_name = soundfont;
    }

    /// Draws the developer panel over the whole `canvas`, a window-sized overlay, from the live
    /// state; nothing is read, allocated or written while no tab is open. The game frame
    /// ([`Self::presentation`]) never carries the panel.
    pub fn render_diagnostic_overlay(&self, canvas: &mut OverlayCanvas<'_>) {
        if !self.hud.is_open() {
            return;
        }
        self.with_hud_view(|view| self.hud.render_overlay(canvas, view));
    }

    /// How many lines the open tab of the developer panel scrolls through, for
    /// [`DiagnosticHud::handle_drag`] and [`DiagnosticHud::handle_scroll`]; 0 while closed.
    pub fn hud_scroll_extent(&self) -> u32 {
        if !self.hud.is_open() {
            return 0;
        }
        self.with_hud_view(|view| {
            if self.hud.is_external() {
                // The rows the Slint panel lists; a card with little room across lists more.
                let rows = self.hud.snapshot(view, self.hud.is_narrow()).rows.len();
                u32::try_from(rows).unwrap_or(u32::MAX)
            } else {
                self.hud.scroll_extent(view)
            }
        })
    }

    /// The open tab of the developer panel as data for the Slint panel
    /// ([`wolf_render::HudSnapshot`]); empty while closed. `narrow` puts a label and its figure on
    /// a row of their own.
    pub fn hud_snapshot(&self, narrow: bool) -> wolf_render::HudSnapshot {
        if !self.hud.is_open() {
            return wolf_render::HudSnapshot::default();
        }
        self.with_hud_view(|view| self.hud.snapshot(view, narrow))
    }

    /// Applies a panel key a front end mapped; true when the panel took it, so the game must not
    /// see it. Like [`DiagnosticHud::handle`], but the scroll keys stop at the end of the list.
    pub fn hud_key(&mut self, key: wolf_render::HudKey) -> bool {
        match key {
            wolf_render::HudKey::ScrollUp if self.hud.is_open() => self.hud_scroll(-1),
            wolf_render::HudKey::ScrollDown if self.hud.is_open() => self.hud_scroll(1),
            _ => self.hud.handle(key),
        }
    }

    /// A finger or pointer moved `dy` pixels down since the panel last scrolled; see
    /// [`DiagnosticHud::handle_drag`]. True when it scrolled.
    pub fn hud_drag(&mut self, dy: i32) -> bool {
        let extent = self.hud_scroll_extent();
        self.hud.handle_drag(dy, extent)
    }

    /// A finger or pointer moved `dx` pixels to the right since the panel last panned; see
    /// [`DiagnosticHud::handle_pan`]. `max_pan` is how many characters the rows overflow the card
    /// ([`crate::SettingsSession::hud_max_pan`]). True when it panned.
    pub fn hud_pan(&mut self, dx: i32, max_pan: u32) -> bool {
        self.hud.handle_pan(dx, max_pan)
    }

    /// The mouse wheel moved `lines` lines, positive toward the end of the list; see
    /// [`DiagnosticHud::handle_scroll`]. True while the panel is open.
    pub fn hud_scroll(&mut self, lines: i32) -> bool {
        let extent = self.hud_scroll_extent();
        self.hud.handle_scroll(lines, extent)
    }

    /// Builds the panel's read-only view of the live state and hands it to `f`.
    fn with_hud_view<R>(&self, f: impl FnOnce(&HudView<'_>) -> R) -> R {
        let memory = self.hud_memory();
        let recent: Vec<String> = self
            .faults
            .iter()
            .rev()
            .take(HUD_RECENT_FAULTS)
            .rev()
            .map(EngineFault::summary)
            .collect();
        let view = HudView {
            runner: &self.events,
            player: &self.player,
            perf: PerfStats {
                ticks: self.tick_count,
                memory: Some(memory),
                fps: self.presented_fps.unwrap_or(self.perf.fps),
                ..self.perf
            },
            audio: AudioStatus {
                telemetry: self.audio_telemetry,
                bgm: self.mixer.bgm(),
                bgs: self.mixer.bgs(0),
                se_voices: self.audio.active_sounds(),
                levels: self.audio_levels,
                soundfont: self.soundfont_name.as_deref(),
            },
            textures: Some(&self.picture_textures),
            stream: self.stream,
            fault_count: self.faults.len(),
            recent_faults: &recent,
        };
        f(&view)
    }

    /// The pictures drawn after the windows ([`PictureSlot::AfterWindows`]).
    fn render_late_pictures(&mut self) {
        // Both orders draw them, after the windows: the loading screen and
        // the battle scenes of the Basic System are pictures from 100,000.
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let scale = self.ui_scale;
        let camera = self.render_camera();
        #[allow(clippy::cast_possible_truncation)]
        let scroll = (camera.x as i32, camera.y as i32);
        let shown = if scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        };
        PictureLayer {
            fonts: &fonts,
            pictures: &self.events.world.pictures,
            textures: &self.picture_textures,
            images: &self.inline_images,
            scroll,
            origin: (0, 0),
            scale,
            order: self.picture_order,
        }
        .draw(shown, PictureSlot::AfterWindows);
    }

    /// Enlarges the scene into [`Self::presentation`] when the windows are
    /// drawn larger than it: what is drawn from here on, the
    /// pictures included, is at presentation resolution.
    fn upscale_scene(&mut self) {
        if self.ui_scale > 1 {
            self.framebuffer
                .upscale_into(self.ui_scale, &mut self.presentation);
        }
    }

    /// The scene without the windows, on the frame shown. `false` when
    /// nothing is to be drawn over it: a frozen screen, or a transition's
    /// first run.
    fn render_scene(&mut self) -> bool {
        // A frozen screen is not drawn: the frame kept shows.
        if self.events.world.screen_transition.frozen
            && let Some(frozen) = &self.frozen_frame
        {
            if self.ui_scale > 1 {
                self.presentation.clone_from(frozen);
            } else {
                self.framebuffer.clone_from(frozen);
            }
            return false;
        }
        // Command 130 mode 2's first run: nothing but the
        // transition, over the cleared screen (the engine's clear color;
        // provisional, Game.exe's clear was not confirmed).
        if self.events.world.screen_transition.hides_scene() {
            self.framebuffer.clear(self.clear_color);
            self.upscale_scene();
            self.draw_transition();
            return false;
        }
        let events = &self.events;
        let diagonal_sprites = events.character_settings.diagonal_sprites;
        let alpha = self.render_alpha;
        let mut entities = event_entities_indexed_at(
            &self.map.events,
            &self.events.actors,
            |index, event| events.shown_page_index_at(index, event),
            &self.event_textures,
            &self.shadow_textures,
            self.tile_size,
            diagonal_sprites,
            alpha,
        );
        // The hero's shadow is number 0 (every character's
        // starts as one zero byte).
        let hero = &self.events.hero;
        let shadow = self
            .shadow_textures
            .first()
            .and_then(Option::as_ref)
            .map(|texture| Shadow {
                texture,
                height: hero.height,
            });
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        // No graphic or no opacity: neither the hero nor its shadow.
        if let Some(texture) = self.player_texture.as_ref().filter(|_| hero.opacity > 0) {
            entities.push(
                RenderEntity::player_at(&self.player, texture, self.tile_size, alpha)
                    .with_opacity(hero.opacity)
                    .with_diagonal_sprites(diagonal_sprites)
                    .with_layout(self.leader_layout)
                    .with_effects(&hero.effects)
                    .with_lift_and_shadow(hero.lift(tile_size), shadow),
            );
        }
        // The followers are drawn while the hero is, among the other
        // characters by depth, with the hero's shadow image.
        if hero.opacity > 0 {
            for (slot, follower) in self.player.followers.iter().enumerate() {
                if self.follower_sprites[slot].is_empty() {
                    continue;
                }
                let Some(texture) = self.follower_textures[slot].as_ref() else {
                    continue;
                };
                let opacity = self
                    .events
                    .follower_actor(slot)
                    .map_or(hero.opacity, |actor| actor.opacity);
                if opacity == 0 {
                    continue;
                }
                let shadow = self
                    .shadow_textures
                    .first()
                    .and_then(Option::as_ref)
                    .map(|texture| Shadow { texture, height: 0 });
                entities.push(
                    RenderEntity::follower_at(follower, texture, self.tile_size, alpha)
                        .with_opacity(opacity)
                        .with_diagonal_sprites(diagonal_sprites)
                        .with_layout(self.follower_layouts[slot])
                        .with_lift_and_shadow(0, shadow),
                );
            }
        }
        // A character on a square (□) tile wades: its feet draw half see-through.
        let ground = MapCollision::new(&self.map, &self.tileset);
        for entity in &mut entities {
            let (x, y) = entity.tile(self.tile_size);
            entity.bush = ground.has_square(x, y);
        }
        let (fog_blend, fog_alpha_value) = self.fog_blend();
        let scene = Scene {
            tilemap: TileMapView {
                map: &self.map,
                tileset: &self.tileset,
                texture: &self.base_texture,
                autotile_textures: &self.autotile_textures,
                autotile_frame: self.autotile_frame,
                tile_size: self.tile_size,
            },
            entities: &entities,
            panorama: self
                .panorama_texture
                .as_ref()
                .zip(self.panorama_spec.as_ref())
                .map(|(texture, spec)| Panorama {
                    texture,
                    accum: self.panorama_accum,
                    scroll_flag: spec.scroll_flag,
                }),
            fog: self
                .fog_texture
                .as_ref()
                .filter(|_| self.fog.is_drawn())
                .map(|texture| Fog {
                    texture,
                    shift: self.fog.shift(),
                    blend: fog_blend,
                    alpha: fog_alpha_value,
                }),
        };
        // The screen shake moves the map and its characters.
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        let shake = self.events.world.screen_shake.offset(tile_size);
        self.fonts
            .borrow_mut()
            .set_shadow_variable(self.system_var(SYSTEM_TEXT_SHADOW));
        self.fonts
            .borrow_mut()
            .set_thickness_variable(self.system_var(SYSTEM_FONT_THICKNESS));
        // Not borrowed from `self`, which the transition drawing needs.
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        // Between two ticks the camera goes with the hero, as the hero's sprite does.
        let camera = self.render_camera();
        #[allow(clippy::cast_possible_truncation)]
        let scroll = (camera.x as i32, camera.y as i32);
        let layer = |scale| PictureLayer {
            fonts: &fonts,
            pictures: &self.events.world.pictures,
            textures: &self.picture_textures,
            images: &self.inline_images,
            scroll,
            origin: (0, 0),
            scale,
            order: self.picture_order,
        };
        let zoom = &self.events.world.map_zoom;
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let shaken = camera.shifted(shake);
        let tone = self.events.world.screen_tone.offsets();
        let extended_camera = extended_view(
            self.extend_aspect.filter(|_| zoom.is_neutral()),
            nominal,
            &shaken,
        );
        // With "Extend Map" the wide scene is drawn once, pictures inside it included, and toned
        // once; its middle is the game's frame. Without it the frame itself is drawn.
        if let Some(wide) = &extended_camera {
            let inset = extended_inset(wide, nominal);
            let inside = layer(1).with_origin(inset);
            draw_extended_scene(
                &mut self.extended_scene,
                wide,
                inset,
                &shaken,
                &scene,
                self.clear_color,
                &inside,
                tone,
            );
        } else {
            self.extended_scene = None;
            if self.picture_order == PictureOrder::AfterScene {
                // Ver 2: the seven picture layers are drawn inside the scene,
                // at the scene's own resolution, and the zoom scales the map
                // around them. The screen tone reaches them with the map.
                let inside = layer(1);
                let mut pictures =
                    |dest: &mut FrameBuffer, slot: PictureSlot| inside.draw(dest, slot);
                render_scene_stacked(
                    &mut self.framebuffer,
                    &shaken,
                    &scene,
                    self.clear_color,
                    &mut PictureStack {
                        pictures: &mut pictures,
                        zoom: Some((zoom.center(), zoom.percent())),
                    },
                );
            } else {
                // The pictures inside the scene are drawn at the scene's own
                // resolution, which Game.exe's screen buffer is; the zoom
                // scales the map around them.
                let inside = layer(1);
                let mut behind =
                    |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::BehindGround);
                let mut over = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::OverGround);
                render_scene_with(
                    &mut self.framebuffer,
                    &shaken,
                    &scene,
                    self.clear_color,
                    &mut SceneInsets {
                        behind_ground: &mut behind,
                        over_ground: &mut over,
                        zoom: Some((zoom.center(), zoom.percent())),
                    },
                );
            }
            // The scene, its map-object pictures (negative IDs) included, is
            // tinted; the screen-space pictures (from 0, drawn below) are not.
            apply_screen_tone(&mut self.framebuffer, tone);
        }
        // The tap's pulse is over the map, under the pictures and windows.
        if let Some(ring) = &self.tap_ring {
            let zoom = (zoom.center(), zoom.percent());
            match (self.extended_scene.as_mut(), &extended_camera) {
                (Some(frame), Some(camera)) => ring.draw(frame, camera, zoom),
                _ => ring.draw(&mut self.framebuffer, &shaken, zoom),
            }
        }
        if self.show_collision || self.show_event_ids {
            match (self.extended_scene.take(), &extended_camera) {
                (Some(mut frame), Some(camera)) => {
                    self.draw_debug_overlays(&mut frame, camera);
                    self.extended_scene = Some(frame);
                }
                _ => {
                    let mut frame =
                        std::mem::replace(&mut self.framebuffer, FrameBuffer::new(0, 0));
                    self.draw_debug_overlays(&mut frame, &shaken);
                    self.framebuffer = frame;
                }
            }
        }
        if let (Some(wide), Some(frame)) = (&extended_camera, self.extended_scene.as_ref()) {
            // The game's frame is the middle of the wide scene, which is all of it drawn.
            let (left, top) = extended_inset(wide, nominal);
            self.framebuffer.copy_region_from(
                frame,
                u32::try_from(left).unwrap_or(0),
                u32::try_from(top).unwrap_or(0),
            );
        }
        // Game.exe draws the pictures on its presentation surface:
        // their text is rasterized at its size there.
        // Not `upscale_scene`: `layer` borrows the pictures.
        if self.ui_scale > 1 {
            self.framebuffer
                .upscale_into(self.ui_scale, &mut self.presentation);
        }
        let scale = self.ui_scale;
        let shown = if scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        };
        layer(scale).draw(shown, PictureSlot::AfterScene);
        if let Some((color, alpha)) = self.events.world.screen_tone.flash_overlay() {
            apply_screen_flash(shown, color, alpha);
        }
        self.draw_transition();
        true
    }

    /// The developer overlays over a scene drawn with `camera` into `frame`: the tiles the hero
    /// cannot stand on tinted ("Show Collision": off the map, blocked by the tileset or held by
    /// a solid event) and each map event's ID at its tile ("Show Event IDs").
    fn draw_debug_overlays(&self, frame: &mut FrameBuffer, camera: &Camera2D) {
        let tile = self.tile_size.max(1);
        let tile_px = i32::try_from(tile).unwrap_or(i32::MAX);
        let at = |tx: i32, ty: i32| {
            camera.world_to_screen(
                tx.saturating_mul(tile_px) as f32,
                ty.saturating_mul(tile_px) as f32,
            )
        };
        if self.show_collision {
            let world = MapCollision::new(&self.map, &self.tileset);
            let solid: HashSet<(i32, i32)> = self
                .events
                .solid_event_tiles(&self.map.events)
                .into_iter()
                .collect();
            #[allow(clippy::cast_possible_truncation)]
            let (left, top) = (camera.x.floor() as i32, camera.y.floor() as i32);
            let (width, height) = (
                i32::try_from(frame.width).unwrap_or(i32::MAX),
                i32::try_from(frame.height).unwrap_or(i32::MAX),
            );
            let columns = left.div_euclid(tile_px)..=left.saturating_add(width).div_euclid(tile_px);
            let rows = top.div_euclid(tile_px)..=top.saturating_add(height).div_euclid(tile_px);
            for ty in rows {
                for tx in columns.clone() {
                    let blocked = !world.on_map(tx, ty)
                        || !world.can_land(tx, ty)
                        || solid.contains(&(tx, ty));
                    if blocked {
                        let (x, y) = at(tx, ty);
                        debug_overlay::tint_tile(
                            frame,
                            x,
                            y,
                            tile,
                            debug_overlay::BLOCKED_FILL,
                            debug_overlay::BLOCKED_BORDER,
                        );
                    }
                }
            }
        }
        if self.show_event_ids {
            for (index, event) in self.map.events.iter().enumerate() {
                let (tx, ty) = self.events.event_position(index, event);
                let (x, y) = at(tx, ty);
                debug_overlay::label(
                    frame,
                    &format!("#{}", event.id),
                    x,
                    y,
                    debug_overlay::LABEL_TEXT,
                    debug_overlay::LABEL_PILL,
                );
            }
        }
    }

    /// The message and choice windows and the input box, over the frame
    /// shown.
    fn render_windows(&mut self) {
        // Retro text (`Game.dat` font mode 2) is laid out and drawn at the
        // logical size and the frame is enlarged afterwards: the
        // windows are drawn on the logical frame and only what they change
        // is enlarged into the presentation.
        let retro = self.ui_scale > 1 && self.fonts.borrow().font_mode() == FontMode::Retro;
        let enlargement = self.ui_scale;
        let scale = if retro { 1 } else { enlargement };
        let mut target = std::mem::replace(
            if enlargement > 1 {
                &mut self.presentation
            } else {
                &mut self.framebuffer
            },
            FrameBuffer::new(0, 0),
        );
        let presentation = retro.then(|| {
            let logical = target.downscale_nearest(enlargement);
            std::mem::replace(&mut target, logical)
        });
        let drawn_over = retro.then(|| target.clone());
        // Not borrowed from `self`, which the window looks need.
        let font_engine = Rc::clone(&self.fonts);
        // The windows start their text at system variable 8, not at
        // `Game.dat`'s base font size.
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        font_engine.borrow_mut().set_base_size(base_size);
        let fonts = font_engine.borrow();
        let look = self.choice_look();
        let placement = self.choice_placement().scaled(scale);
        let mut continue_look = self.continue_look();
        continue_look.placement = continue_look.placement.scaled(scale);
        let message = self.events.shown_message();
        let choices = self.events.interpreter.choices();
        let style = WindowStyle {
            skin: &self.window_skin,
            images: &self.inline_images,
            fonts: &fonts,
            scale,
        };
        let draw = |target: &mut FrameBuffer| {
            if let Some(message) = message {
                // The continue icon shows while the message is alone: from a `\!` or from when all is
                // shown, until it closes; without Text_Pause
                // the engine's triangle blinks instead.
                let blink = self.window_skin.pause.is_some()
                    || (self.tick_count / TICKS_PER_INDICATOR_BLINK).is_multiple_of(2);
                let waiting = (blink && choices.is_none() && message.shows_continue_icon())
                    .then_some(continue_look);
                render_message(
                    target,
                    &message.lines,
                    (Some(message.reveal()), self.message_origin()),
                    waiting,
                    style,
                );
            }
            if let Some(prompt) = choices {
                render_choices_colored(
                    target,
                    (&prompt.options, &prompt.colors),
                    prompt.cursor,
                    placement,
                    style,
                    look,
                );
            }
            if let Some(entry) = &self.text_entry {
                let hint = if entry.is_cancellable() {
                    "Enter: OK  Esc: Cancel"
                } else {
                    "Enter: OK"
                };
                let blink = (self.tick_count / TICKS_PER_INDICATOR_BLINK).is_multiple_of(2);
                render_text_entry(
                    target,
                    &fonts,
                    hint,
                    entry.text(),
                    entry.cursor(),
                    blink,
                    &self.window_skin,
                    scale,
                );
            }
        };
        let glyphs = if retro {
            Some(fonts.defer_glyphs(|| draw(&mut target)))
        } else {
            draw(&mut target);
            None
        };
        if let (Some(mut presentation), Some(before)) = (presentation, drawn_over) {
            presentation.enlarge_changes(&before, &target, enlargement);
            fonts.draw_enlarged(&mut presentation, &glyphs.unwrap_or_default(), enlargement);
            target = presentation;
        }
        drop(fonts);
        *(if enlargement > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        }) = target;
    }

    /// Centers the camera on the middle of the hero's tile, clamped to the map. With "Extend Map"
    /// on (and the map not zoomed) it is the widened view that is clamped, so the map's edges stick
    /// to the screen's edges instead of the nominal view's and no void shows outside a map big
    /// enough to fill the screen.
    fn follow_hero(&mut self) {
        self.camera = self.followed_camera(self.camera.clone(), 0.0);
    }

    /// `camera` moved to follow the hero as the hero is drawn `alpha` of a tick past the last one
    /// ([`Self::follow_hero`] for `0.0`).
    fn followed_camera(&self, mut camera: Camera2D, alpha: f32) -> Camera2D {
        let tile = self.tile_size as f32;
        let (x, y) = self.player.render_position_at(tile, alpha);
        let (target_x, target_y) = (x + tile / 2.0, y + tile / 2.0);
        let (map_w, map_h) = (self.map.width as f32 * tile, self.map.height as f32 * tile);
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let extended = self
            .extend_aspect
            .filter(|_| self.events.world.map_zoom.is_neutral())
            .map(|aspect| Camera2D::extended_size(aspect, nominal.0, nominal.1));
        match extended {
            Some(extended) => camera.update_extended(target_x, target_y, map_w, map_h, extended),
            None => camera.update(target_x, target_y, map_w, map_h),
        }
        camera
    }

    /// The camera the next frame is drawn with: the one of the last tick, or, between ticks
    /// ([`Self::set_render_alpha`]), the one that follows the hero as the hero is then drawn,
    /// moved by the scroll of command 281 as [`Self::update_camera`] moves it.
    fn render_camera(&self) -> Camera2D {
        if self.render_alpha <= 0.0 {
            return self.camera.clone();
        }
        let mut camera = self.followed_camera(self.camera.clone(), self.render_alpha);
        // A copy: drawing a frame between ticks must not move the scroll's own state.
        let mut scroll = self.events.world.screen_scroll;
        let (x, y) = scroll.camera((camera.x, camera.y));
        camera.x = x;
        camera.y = y;
        camera
    }

    /// Centers the camera on the middle of the player's tile.
    fn update_camera(&mut self) {
        self.follow_hero();
        // The scroll of command 281 moves it, or a lock pins it.
        let (x, y) = self
            .events
            .world
            .screen_scroll
            .camera((self.camera.x, self.camera.y));
        self.camera.x = x;
        self.camera.y = y;
    }
}

/// The camera of the map scene past the game's frame for [`EngineHost::extended_frame`]: `camera`
/// widened to a screen of shape `aspect` (width over height). `None` when "Extend Map" is off or
/// the map is zoomed (`aspect` is `None`), or the screen has the game's own shape.
fn extended_view(aspect: Option<f32>, nominal: (u32, u32), camera: &Camera2D) -> Option<Camera2D> {
    aspect
        .map(|aspect| camera.with_aspect_extension(aspect, nominal.0, nominal.1))
        .filter(|extended| (extended.viewport_width, extended.viewport_height) != nominal)
}

/// Where the game's frame starts in the extended scene `wide`: the extension is split evenly
/// between the two sides ([`Camera2D::extended_size`]).
fn extended_inset(wide: &Camera2D, nominal: (u32, u32)) -> (i32, i32) {
    let half =
        |wide: u32, nominal: u32| i32::try_from(wide.saturating_sub(nominal) / 2).unwrap_or(0);
    (
        half(wide.viewport_width, nominal.0),
        half(wide.viewport_height, nominal.1),
    )
}

/// Draws the map scene past the game's frame for [`EngineHost::extended_frame`] into `slot` with
/// the camera `wide` (`camera` widened), and tones it. The game's frame is the part of it that starts
/// at `inset`; the panorama and fog, which a frame anchors to its own corner, are moved so that
/// part shows what the game's own frame does.
#[allow(clippy::too_many_arguments)]
fn draw_extended_scene(
    slot: &mut Option<FrameBuffer>,
    wide: &Camera2D,
    inset: (i32, i32),
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    inside: &PictureLayer<'_>,
    tone: [i32; 3],
) {
    let size = (wide.viewport_width, wide.viewport_height);
    let frame = slot.get_or_insert_with(|| FrameBuffer::new(0, 0));
    if (frame.width, frame.height) != size {
        *frame = FrameBuffer::new(size.0, size.1);
    }
    let scene = Scene {
        panorama: scene
            .panorama
            .map(|panorama| panorama.for_wider_view(camera, wide, inset)),
        fog: scene.fog.map(|fog| fog.inset_by(inset)),
        ..*scene
    };
    if inside.order == PictureOrder::AfterScene {
        let mut pictures = |dest: &mut FrameBuffer, slot: PictureSlot| inside.draw(dest, slot);
        render_scene_stacked(
            frame,
            wide,
            &scene,
            clear_color,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom: None,
            },
        );
    } else {
        let mut behind = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::BehindGround);
        let mut over = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::OverGround);
        render_scene_with(
            frame,
            wide,
            &scene,
            clear_color,
            &mut SceneInsets {
                behind_ground: &mut behind,
                over_ground: &mut over,
                zoom: None,
            },
        );
    }
    apply_screen_tone(frame, tone);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;
    use wolf_core::TextInputRequest;
    use wolf_parsers::{EventCommand, WolfString};

    /// A 1 x 1 opaque red PNG.
    const RED_PNG: [u8; 70] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn panorama(file: &str, speed_x: i32, speed_y: i32, scroll_flag: i32) -> MapPanoramaSpec {
        MapPanoramaSpec {
            file: file.to_owned(),
            speed_x,
            speed_y,
            scroll_flag,
        }
    }

    /// A synthetic game whose `Data` folder holds `Fog/sky.png`.
    fn host_with_fog() -> EngineHost {
        let mut files = MemoryFiles::new();
        files.insert("Fog/sky.png", RED_PNG.to_vec());
        let mut game = AssetLoader::load_from(None);
        game.files = Some(Rc::new(files));
        EngineHost::new(game)
    }

    #[test]
    fn a_new_panorama_is_loaded_and_restarts_its_scroll() {
        let mut host = host_with_fog();
        host.panorama_accum = (5.0, 5.0);
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 8, 0, 1))));
        assert_eq!(host.panorama_spec, Some(panorama("Fog/sky.png", 8, 0, 1)));
        assert_eq!(host.panorama_texture.as_ref().map(|t| t.width), Some(1));
        assert_eq!(host.panorama_accum, (0.0, 0.0));
    }

    #[test]
    fn the_same_panorama_keeps_its_scroll() {
        let mut host = host_with_fog();
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 8, 0, 1))));
        host.panorama_accum = (5.0, 2.0);
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 8, 0, 1))));
        assert_eq!(host.panorama_accum, (5.0, 2.0));
    }

    #[test]
    fn a_disabled_panorama_is_cleared() {
        let mut host = host_with_fog();
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 0, 0, 1))));
        host.apply_panorama(Some(None));
        assert_eq!(host.panorama_spec, None);
        assert!(host.panorama_texture.is_none());
    }

    #[test]
    fn a_keep_leaves_the_panorama_unchanged() {
        let mut host = host_with_fog();
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 0, 0, 1))));
        host.apply_panorama(None);
        assert_eq!(host.panorama_spec, Some(panorama("Fog/sky.png", 0, 0, 1)));
        assert!(host.panorama_texture.is_some());
    }

    #[test]
    fn a_panorama_file_that_does_not_load_draws_nothing() {
        let mut host = host_with_fog();
        host.apply_panorama(Some(Some(panorama("Fog/missing.png", 0, 0, 1))));
        assert!(host.panorama_texture.is_none());
    }

    #[test]
    fn the_panorama_scrolls_by_an_eighth_of_its_speed_each_tick() {
        let mut host = host_with_fog();
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 4, -16, 1))));
        host.step();
        host.step();
        assert_eq!(host.panorama_accum, (1.0, -4.0));
    }

    #[test]
    fn the_panorama_shows_where_the_ground_is_empty() {
        let mut host = host_with_fog();
        host.map.tiles.fill(u32::MAX);
        host.render();
        assert_ne!(host.framebuffer.get_pixel(0, 0), Some(Color::RED));
        host.apply_panorama(Some(Some(panorama("Fog/sky.png", 0, 0, 0))));
        host.render();
        assert_eq!(host.framebuffer.get_pixel(0, 0), Some(Color::RED));
    }

    /// A `width` x `height` PNG whose top-left pixel is opaque white and
    /// the rest transparent.
    fn fog_png(width: u32, height: u32) -> Vec<u8> {
        let mut image = image::RgbaImage::new(width, height);
        image.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    /// The synthetic host (a 320 x 240 screen) with `Fog/dust.png` of
    /// `size` in its files and a fog list in its system database: row 0
    /// names `Fog/dust.png` (speeds 20 and -30, link 0), row 1 a file that
    /// is not there.
    fn host_with_fog_list(size: (u32, u32)) -> EngineHost {
        use wolf_parsers::{
            DbDataEntry, DbFieldSchema, DbType, DbValueIndex, WolfDatabase, WolfString,
        };
        let mut files = MemoryFiles::new();
        files.insert("Fog/dust.png", fog_png(size.0, size.1));
        let mut game = AssetLoader::load_from(None);
        game.files = Some(Rc::new(files));
        let mut host = EngineHost::new(game);
        let field = |name: &str, value_index| DbFieldSchema {
            name: WolfString::new(name),
            field_type: 0,
            unknown1: WolfString::default(),
            string_args: Vec::new(),
            int_args: Vec::new(),
            default_value: 0,
            value_index,
        };
        let row = |file: &str, x, y, link| DbDataEntry {
            name: WolfString::default(),
            int_values: vec![x, y, link],
            string_values: vec![WolfString::new(file)],
        };
        let mut types: Vec<DbType> = (0..=wolf_core::PANORAMA_IMAGE_TYPE)
            .map(|n| DbType {
                name: WolfString::new(format!("Type {n}")),
                description: WolfString::default(),
                fields: Vec::new(),
                data: Vec::new(),
                unknown1: 0,
                index_infos: Vec::new(),
            })
            .collect();
        types[wolf_core::PANORAMA_IMAGE_TYPE].fields = vec![
            field("File", DbValueIndex::String(0)),
            field("Speed X", DbValueIndex::Int(0)),
            field("Speed Y", DbValueIndex::Int(1)),
            field("Link", DbValueIndex::Int(2)),
        ];
        types[wolf_core::PANORAMA_IMAGE_TYPE].data = vec![
            row("Fog/dust.png", 20, -30, 0),
            row("Fog/gone.png", 1, 1, 0),
        ];
        host.events.world.databases.system = Some(WolfDatabase {
            is_utf8: true,
            types,
        });
        host
    }

    fn set_fog(host: &mut EngineHost, number: i32) {
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::SYSTEM_FOG_NUMBER, number);
    }

    #[test]
    fn a_game_with_no_fog_number_draws_no_fog() {
        let mut host = host_with_fog_list((320, 240));
        host.step();
        assert!(host.fog_texture.is_none());
        assert!(!host.fog.is_drawn());
        assert!(host.faults().is_empty());
    }

    #[test]
    fn a_fog_number_loads_its_image_and_writes_the_row_speeds() {
        let mut host = host_with_fog_list((320, 240));
        set_fog(&mut host, 0);
        host.step();
        assert_eq!(host.fog_texture.as_ref().map(|t| t.width), Some(320));
        assert!(host.fog.is_drawn());
        let variables = &host.events.world.variables;
        assert_eq!(variables.system_var(wolf_core::SYSTEM_FOG_SPEED_X), 20);
        assert_eq!(variables.system_var(wolf_core::SYSTEM_FOG_SPEED_Y), -30);
    }

    #[test]
    fn the_fog_scrolls_each_tick_by_its_speed_variables() {
        let mut host = host_with_fog_list((320, 240));
        set_fog(&mut host, 0);
        host.step();
        host.step();
        // Two ticks of 20 eighths across: 40. Down, each tick adds 1920 - 30
        // eighths: 3780, and (3780 + 1920) mod 1920 = 1860.
        assert_eq!(host.fog.output(), (40, 1860));
        assert_eq!(host.fog.shift(), (5, 232));
    }

    #[test]
    fn a_fog_image_that_is_not_there_is_reported_and_draws_nothing() {
        let mut host = host_with_fog_list((320, 240));
        set_fog(&mut host, 1);
        host.step();
        assert!(host.fog_texture.is_none());
        assert!(!host.fog.is_drawn());
        assert_eq!(host.faults().len(), 1, "{:?}", host.faults());
        assert_eq!(host.faults()[0].category, FaultCategory::MissingImage);
        // It does not complain every tick.
        host.step();
        assert_eq!(host.faults().len(), 1);
    }

    #[test]
    fn a_fog_number_past_the_list_is_reported_and_draws_nothing() {
        let mut host = host_with_fog_list((320, 240));
        set_fog(&mut host, 7);
        host.step();
        assert!(!host.fog.is_drawn());
        assert_eq!(host.faults().len(), 1, "{:?}", host.faults());
    }

    #[test]
    fn a_fog_image_not_larger_than_the_screen_is_reported() {
        let mut host = host_with_fog_list((319, 240));
        set_fog(&mut host, 0);
        host.step();
        assert!(host.fog_texture.is_none());
        assert!(!host.fog.is_drawn());
        assert_eq!(host.faults().len(), 1, "{:?}", host.faults());
    }

    #[test]
    fn minus_one_takes_the_fog_away() {
        let mut host = host_with_fog_list((320, 240));
        set_fog(&mut host, 0);
        host.step();
        set_fog(&mut host, -1);
        host.step();
        assert!(host.fog_texture.is_none());
        assert!(!host.fog.is_drawn());
    }

    #[test]
    fn the_fog_is_drawn_over_the_map_with_the_blend_and_opacity_variables() {
        let mut host = host_with_fog_list((320, 240));
        host.map.tiles.fill(u32::MAX);
        set_fog(&mut host, 0);
        // Tick 1 puts the output at (20, 1890) eighths: the image's
        // white corner lands at screen (2, 236).
        host.step();
        host.render();
        assert_eq!(host.fog.shift(), (2, 236));
        assert_eq!(host.framebuffer.get_pixel(2, 236), Some(Color::WHITE));
        // Opacity 0 draws nothing.
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::SYSTEM_FOG_OPACITY, 0);
        host.render();
        assert_ne!(host.framebuffer.get_pixel(2, 236), Some(Color::WHITE));
    }

    #[test]
    fn synthetic_games_run_without_files() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        assert_eq!((host.player.tile_x, host.player.tile_y), (10, 7));
        host.input.right = true;
        for _ in 0..wolf_core::DEFAULT_WALK_TICKS {
            host.step();
        }
        host.input.right = false;
        host.step(); // released: the step completes
        assert_eq!(host.player.tile_x, 11);
        host.render();
        assert_eq!(
            (host.framebuffer.width, host.framebuffer.height),
            (320, 240)
        );
        assert_eq!(host.transfer(0, 1, 1), Err(TransferError::NoDataDirectory));
    }

    #[test]
    fn the_hero_and_its_shadow_are_not_drawn_without_a_graphic_or_when_transparent() {
        // `hero.graphic` empty or an opacity of 0 draws nothing.
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.render();
        let visible = host.framebuffer.pixels.clone();
        host.events.hero.opacity = 0;
        host.render();
        let transparent = host.framebuffer.pixels.clone();
        assert_ne!(visible, transparent, "the hero was drawn");
        host.events.hero.opacity = u8::MAX;
        host.player_texture = None;
        host.render();
        assert_eq!(host.framebuffer.pixels, transparent);
    }

    #[test]
    fn the_player_texture_follows_the_party_leader() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        // An empty leader the party never changed keeps the starting graphic.
        host.load_leader_sprite();
        assert!(host.player_texture.is_some());
        // A leader taken away leaves the hero without one.
        host.leader_sprite = "CharaChip/Hero.png".to_owned();
        host.load_leader_sprite();
        assert!(host.player_texture.is_none());
        assert_eq!(host.leader_sprite, "");
    }

    #[test]
    fn follower_textures_follow_the_party_slots() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        // Unused slots have no sheet.
        host.load_follower_sprites();
        assert!(host.follower_textures.iter().all(Option::is_none));
        // A slot filled with a sprite the host cannot load warns and keeps
        // none, without asking again until the slot changes.
        // (Party position 1 is the leader, 2 the first follower.)
        host.events.world.party.insert(2, "CharaChip/Friend.png");
        host.load_follower_sprites();
        assert_eq!(host.follower_sprites[0], "CharaChip/Friend.png");
        assert!(host.follower_textures[0].is_none());
        // A slot taken away is forgotten.
        host.events.world.party.remove(2);
        host.load_follower_sprites();
        assert_eq!(host.follower_sprites[0], "");
    }

    #[test]
    fn follower_route_44_sheet_overrides_party_sprite_in_host() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.events.world.party.insert(2, "CharaChip/Friend.png");
        host.load_follower_sprites();
        assert_eq!(host.follower_sprites[0], "CharaChip/Friend.png");
        // Route command 44 on the follower sets its own sheet, which wins
        // over the party slot.
        host.events
            .follower_actor_mut(0)
            .expect("follower 0")
            .sprite = Some("CharaChip/Mask.png".to_owned());
        host.load_follower_sprites();
        assert_eq!(host.follower_sprites[0], "CharaChip/Mask.png");
        // An emptied party slot still draws the sheet the route assigned.
        host.events.world.party.remove(2);
        host.load_follower_sprites();
        assert_eq!(host.follower_sprites[0], "CharaChip/Mask.png");
    }

    #[test]
    fn followers_are_drawn_beside_the_hero_while_it_shows() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.events.world.party.insert(2, "CharaChip/Friend.png");
        // Borrow the hero's sheet for the follower, one tile off the hero.
        host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
        host.follower_textures[0].clone_from(&host.player_texture);
        let (x, y) = (host.player.tile_x, host.player.tile_y);
        host.player.followers[0].warp(x - 1, y, host.player.facing);
        host.render();
        let with_follower = host.framebuffer.pixels.clone();
        host.follower_textures[0] = None;
        host.render();
        assert_ne!(host.framebuffer.pixels, with_follower, "follower drawn");

        // A transparent hero takes the party with it.
        host.follower_textures[0].clone_from(&host.player_texture);
        host.events.hero.opacity = 0;
        host.render();
        let hidden = host.framebuffer.pixels.clone();
        host.follower_textures[0] = None;
        host.render();
        assert_eq!(host.framebuffer.pixels, hidden);
    }

    #[test]
    fn a_follower_is_drawn_at_its_own_opacity() {
        use wolf_core::actor::RouteTarget;
        use wolf_core::{CharacterChange, CharacterChangeRequest};
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.events.world.party.insert(2, "CharaChip/Friend.png");
        host.follower_sprites[0] = "CharaChip/Friend.png".to_owned();
        host.follower_textures[0].clone_from(&host.player_texture);
        let (x, y) = (host.player.tile_x, host.player.tile_y);
        host.player.followers[0].warp(x - 1, y, host.player.facing);
        host.render();
        let opaque = host.framebuffer.pixels.clone();

        // Command 290 on the first follower: opacity 0 hides it alone.
        host.events
            .world
            .character_changes
            .push(CharacterChangeRequest {
                target: RouteTarget::Follower(0),
                change: CharacterChange::Opacity(0),
            });
        host.step();
        let (x, y) = (host.player.tile_x, host.player.tile_y);
        host.player.followers[0].warp(x - 1, y, host.player.facing);
        host.render();
        let hidden = host.framebuffer.pixels.clone();
        host.follower_textures[0] = None;
        host.render();
        assert_eq!(host.framebuffer.pixels, hidden, "follower not drawn");
        assert_ne!(hidden, opaque);
    }

    #[test]
    fn map_chip_overwrites_reach_the_map_and_reconnect_autotiles() {
        // Command 242 queues rectangles; the host writes them into
        // its map, where collision and drawing read them.
        use wolf_core::map_edit::ChipOverwrite;
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let (w, h) = (host.map.width as usize, host.map.height as usize);
        let at = |layer: usize, x: usize, y: usize| (layer * h + y) * w + x;
        for y in 3..=5 {
            for x in 3..=5 {
                host.map.tiles[at(1, x, y)] = 304_444;
            }
        }
        host.events.world.map_chip_overwrites.push(ChipOverwrite {
            layer: 1,
            x: 5,
            y: 4,
            width: 1,
            height: 1,
            tile: 7,
        });
        host.step();
        assert_eq!(host.map.tiles[at(1, 5, 4)], 7);
        assert_eq!(
            host.map.tiles[at(1, 4, 4)],
            304_141,
            "an edge faces the gap"
        );
        assert!(host.events.world.map_chip_overwrites.is_empty());
    }

    #[test]
    fn a_tileset_request_changes_the_maps_tileset() {
        // Command 241 asks; without game files only the map's ID changes.
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let before = host.map.tileset_id;
        host.events.world.tileset_request = Some(before + 1);
        host.step();
        assert_eq!(host.map.tileset_id, before + 1);
        assert_eq!(host.events.world.tileset_request, None);
    }

    #[test]
    fn the_camera_follows_the_screen_scroll() {
        use wolf_core::screen::SCROLL_INSTANT;
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.step();
        let still = (host.camera.x, host.camera.y);
        host.events
            .world
            .screen_scroll
            .scroll_by(16, 8, SCROLL_INSTANT);
        host.step();
        assert_eq!(
            (host.camera.x, host.camera.y),
            (still.0 + 16.0, still.1 + 8.0)
        );
        // A lock keeps it there while the hero walks.
        host.events.world.screen_scroll.lock();
        host.step();
        let locked = (host.camera.x, host.camera.y);
        host.player.warp_to(HalfPoint::of_tile(15, 10));
        host.step();
        assert_eq!((host.camera.x, host.camera.y), locked);
    }

    #[test]
    fn extend_map_draws_more_map_around_the_games_own_frame() {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.step();
        host.render();
        assert!(host.extended_frame().is_none(), "off by default");

        // A 20:9 screen over the 320 x 240 game: 533 columns, made 534; the game's frame is in the
        // middle.
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.render();
        let shown = host.presentation().clone();
        let frame = host.extended_frame().expect("an extended frame").clone();
        assert_eq!((frame.width, frame.height), (534, 240));
        for y in 0..shown.height {
            for x in 0..shown.width {
                assert_eq!(
                    frame.get_pixel(x + 107, y),
                    shown.get_pixel(x, y),
                    "({x}, {y})"
                );
            }
        }

        // A tall screen gets rows instead.
        host.set_extend_aspect(Some(9.0 / 16.0));
        host.render();
        let tall = host.extended_frame().expect("an extended frame");
        assert_eq!((tall.width, tall.height), (320, 570));

        // Back to the game's own shape, bad shapes and off: nothing extra.
        for aspect in [Some(4.0 / 3.0), Some(0.0), Some(f32::NAN), None] {
            host.set_extend_aspect(aspect);
            host.render();
            assert!(host.extended_frame().is_none(), "{aspect:?}");
        }
    }

    #[test]
    fn extend_map_clamps_the_widened_view_to_the_map() {
        let mut host = host_with_a_parallel_event();
        host.step();
        let tile = host.tile_size as f32;
        let map_w = host.map.width as f32 * tile;
        host.set_extend_aspect(Some(20.0 / 9.0));
        let widened_left = host.camera.x - 107.0;
        if map_w >= 534.0 {
            assert!(
                (0.0..=map_w - 534.0).contains(&widened_left),
                "the widened view stays inside the map: {widened_left}"
            );
        } else {
            assert_eq!(
                widened_left,
                -(534.0 - map_w) / 2.0,
                "a small map is centered"
            );
        }
        // Nothing widens a zoomed map or one without the option: the nominal clamp is back.
        host.set_extend_aspect(None);
        let nominal_left = host.camera.x;
        if map_w >= 320.0 {
            assert!((0.0..=map_w - 320.0).contains(&nominal_left));
        }
    }

    #[test]
    fn render_composes_the_extended_frame_and_the_front_end_shows_it() {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.step();
        host.render();
        assert_eq!(host.scene_size(), host.resolution());
        assert_eq!(host.resolution(), (320, 240));
        assert_eq!(host.shown_frame(), host.presentation(), "off by default");

        host.set_extend_aspect(Some(20.0 / 9.0));
        host.render();
        assert_eq!(host.scene_size(), (534, 240));
        let shown = host.shown_frame().clone();
        assert_eq!((shown.width, shown.height), (534, 240));
        let game = host.presentation();
        for y in 0..game.height {
            for x in 0..game.width {
                assert_eq!(
                    shown.get_pixel(x + 107, y),
                    game.get_pixel(x, y),
                    "({x}, {y})"
                );
            }
        }

        // Off again, or a frame with no scene to extend: the game's own frame.
        host.set_extend_aspect(None);
        host.render();
        assert_eq!(host.shown_frame(), host.presentation());
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.render();
        host.events.world.screen_transition.frozen = true;
        host.frozen_frame = Some(host.framebuffer.clone());
        host.render();
        assert_eq!(host.shown_frame(), host.presentation(), "frozen");
    }

    #[test]
    fn the_enlarged_margins_meet_the_games_frame_without_a_seam() {
        for ui_scale in [1, 2, 3] {
            let mut host = host_with_a_parallel_event();
            host.clear_color = Color::RED;
            host.set_ui_scale(ui_scale);
            host.set_extend_aspect(Some(20.0 / 9.0));
            host.step();
            host.render();
            let factor = ui_scale.max(1);
            let scene = host.extended_scene.clone().expect("an extended scene");
            let shown = host.shown_frame().clone();
            let game = host.presentation().clone();
            let left = (shown.width - game.width) / 2;
            // The margin is a whole number of the scene's pixels on both sides.
            assert_eq!(left % factor, 0, "ui scale {factor}");
            assert_eq!(shown.width - game.width, 2 * left, "ui scale {factor}");
            // Everything outside the game's frame is the scene enlarged, to the pixel.
            for y in 0..shown.height {
                for x in 0..shown.width {
                    let in_game = x >= left && x < left + game.width;
                    let expected = if in_game {
                        game.get_pixel(x - left, y)
                    } else {
                        scene.get_pixel(x / factor, y / factor)
                    };
                    assert_eq!(
                        shown.get_pixel(x, y),
                        expected,
                        "({x}, {y}) at ui scale {factor}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_extended_frame_is_at_the_ui_scale_and_its_scene_is_not() {
        let mut host = host_with_a_parallel_event();
        host.set_ui_scale(2);
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        assert_eq!(host.scene_size(), (534, 240));
        assert_eq!(
            (host.shown_frame().width, host.shown_frame().height),
            (1068, 480)
        );
    }

    /// The part of `scene` that starts at `(left, top)` and is `size` large.
    fn middle_of(scene: &FrameBuffer, size: (u32, u32), at: (u32, u32)) -> FrameBuffer {
        let mut middle = FrameBuffer::new(size.0, size.1);
        middle.copy_region_from(scene, at.0, at.1);
        middle
    }

    #[test]
    fn the_wide_scene_alone_gives_the_games_frame_its_middle() {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.events.world.screen_tone.change([130, 90, 120], 0);
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        let scene = host.extended_scene.clone().expect("an extended scene");
        // One pass: the game's frame is cut out of the wide scene, tone included.
        assert_eq!(host.framebuffer, middle_of(&scene, (320, 240), (107, 0)));
        // And it is what a screen of the game's own shape draws, from the same camera.
        let wide_frame = host.framebuffer.clone();
        host.extend_aspect = None;
        host.render();
        assert_eq!(host.framebuffer, wide_frame);
    }

    #[test]
    fn pictures_inside_the_scene_are_drawn_once_into_the_wide_scene() {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
        for order in [PictureOrder::AfterScene, PictureOrder::Legacy] {
            for link_to_scroll in [false, true] {
                let mut host = host_with_a_parallel_event();
                host.picture_order = order;
                host.clear_color = Color::RED;
                host.events.world.screen_tone.change([130, 90, 120], 0);
                host.set_extend_aspect(Some(20.0 / 9.0));
                host.step();
                host.render();
                let bare = host.framebuffer.clone();
                for (id, x, y) in [(-1, 12, 20), (-150_000, 60, 8), (-300_000, 4, 4)] {
                    host.events.world.pictures.apply(PictureCommand {
                        ids: (id, id),
                        delay: 0,
                        action: PictureAction::Show {
                            source: PictureSource::Window {
                                file: "<SQUARE>".to_owned(),
                                width: 30,
                                height: 30,
                            },
                            change: PictureChange {
                                x: Some(x),
                                y: Some(y),
                                link_to_scroll,
                                ..PictureChange::default()
                            },
                        },
                    });
                }
                host.step();
                host.render();
                let wide_frame = host.framebuffer.clone();
                let scene = host.extended_scene.clone().expect("an extended scene");
                assert_eq!((scene.width, scene.height), (534, 240));
                assert_ne!(wide_frame, bare, "the pictures are in the game's frame");
                assert_eq!(
                    wide_frame,
                    middle_of(&scene, (320, 240), (107, 0)),
                    "one pass: {order:?}, linked {link_to_scroll}"
                );
                // The game's frame is what a screen of its own shape draws, pictures and tone
                // included.
                host.extend_aspect = None;
                host.render();
                assert_eq!(
                    host.framebuffer, wide_frame,
                    "{order:?}, linked {link_to_scroll}"
                );
            }
        }
    }

    #[test]
    fn the_extended_frame_is_the_scene_itself_at_ui_scale_1_and_the_output_above() {
        for ui_scale in [1, 2] {
            let mut host = host_with_a_parallel_event();
            host.clear_color = Color::RED;
            host.set_ui_scale(ui_scale);
            host.set_extend_aspect(Some(20.0 / 9.0));
            host.step();
            host.render();
            let scene = host.extended_scene.clone().expect("an extended scene");
            let game = host.presentation().clone();
            let factor = ui_scale.max(1);
            let shown = host.shown_frame().clone();
            assert_eq!(
                (shown.width, shown.height),
                (scene.width * factor, scene.height * factor),
                "ui scale {ui_scale}"
            );
            // The game's frame is in the middle, drawn over what the scene held there.
            let left = (shown.width - game.width) / 2;
            let top = (shown.height - game.height) / 2;
            assert_eq!(
                middle_of(&shown, (game.width, game.height), (left, top)),
                game,
                "ui scale {ui_scale}"
            );
            // The margins are the scene's, enlarged.
            assert_eq!(
                shown.get_pixel(0, 0),
                scene.get_pixel(0, 0),
                "ui scale {ui_scale}"
            );
            let extended = host.extended_frame().expect("an extended frame").clone();
            assert_eq!(extended, shown, "ui scale {ui_scale}");
            if ui_scale == 1 {
                // No copy at this scale: the scene is what is shown.
                assert!(std::ptr::eq(
                    host.shown_frame(),
                    host.extended_scene.as_ref().unwrap()
                ));
                assert!(std::ptr::eq(
                    host.extended_frame().unwrap(),
                    host.extended_scene.as_ref().unwrap()
                ));
            } else {
                assert!(std::ptr::eq(host.shown_frame(), &host.extended_output));
            }
        }
    }

    #[test]
    fn the_scene_keeps_its_margins_when_the_ui_scale_changes_without_a_render() {
        let mut host = host_with_a_parallel_event();
        host.clear_color = Color::RED;
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        let scene = host.extended_scene.clone().expect("an extended scene");
        host.set_ui_scale(2);
        let frame = host.extended_frame().expect("an extended frame").clone();
        assert_eq!(
            (frame.width, frame.height),
            (scene.width * 2, scene.height * 2)
        );
        // The margins on the left are the scene's left columns, enlarged.
        for y in [0, frame.height / 2, frame.height - 1] {
            for x in [0, 1, 100] {
                assert_eq!(
                    frame.get_pixel(x, y),
                    scene.get_pixel(x / 2, y / 2),
                    "({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn the_tap_ring_is_drawn_on_the_extended_map_too() {
        let mut host = host_with_a_parallel_event();
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        let before = host.extended_scene.clone().expect("an extended scene");
        host.tap_ring = Some(TapRing::at_tile((1, 1), 16));
        host.render();
        assert_ne!(host.extended_scene.as_ref(), Some(&before));
    }

    #[test]
    fn a_two_finger_tap_is_a_cancel_unless_the_setting_is_off() {
        let mut host = script_screen();
        assert!(host.two_finger_cancel);
        host.two_finger_cancel = false;
        assert!(!host.assist_tap(Tap::Two));
        run(&mut host, 3);
        assert_eq!(pressed(&host, 0), 0, "no cancel was pressed");
        // A one-finger tap is still a confirm.
        assert!(host.assist_tap(Tap::One((100, 100))));
        run(&mut host, 3);
        assert_eq!(pressed(&host, 0), 10);
        host.two_finger_cancel = true;
        assert!(host.assist_tap(Tap::Two));
        run(&mut host, 3);
        assert_eq!(pressed(&host, 1), 11);
    }

    #[test]
    fn the_developer_overlays_draw_only_when_asked() {
        let mut host = host_with_a_parallel_event();
        host.step();
        host.render();
        let plain = host.framebuffer.clone();
        host.show_collision = true;
        host.render();
        let collision = host.framebuffer.clone();
        assert_ne!(collision, plain, "blocked tiles are tinted");
        host.show_collision = false;
        host.show_event_ids = true;
        host.render();
        let ids = host.framebuffer.clone();
        assert_ne!(ids, plain, "event IDs are drawn");
        host.show_event_ids = false;
        host.render();
        assert_eq!(host.framebuffer, plain, "and gone with the switches");
    }

    #[test]
    fn the_developer_overlays_follow_into_the_extended_map() {
        let mut host = host_with_a_parallel_event();
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.step();
        host.render();
        let plain = host.extended_scene.clone().expect("an extended scene");
        host.show_collision = true;
        host.render();
        assert_ne!(host.extended_scene.as_ref(), Some(&plain));
    }

    #[test]
    fn extend_map_follows_the_ui_scale_and_leaves_a_zoomed_map_alone() {
        let mut host = host_with_a_parallel_event();
        host.step();
        host.set_extend_aspect(Some(20.0 / 9.0));
        host.set_ui_scale(2);
        host.render();
        let shown = host.presentation().clone();
        let frame = host.extended_frame().expect("an extended frame").clone();
        assert_eq!((frame.width, frame.height), (1068, 480));
        assert_eq!(frame.get_pixel(214, 0), shown.get_pixel(0, 0));
        assert_eq!(frame.get_pixel(214 + 639, 479), shown.get_pixel(639, 479));

        host.events.world.map_zoom.change(0, 0, 150, 0);
        host.step();
        host.render();
        assert!(!host.events.world.map_zoom.is_neutral());
        assert!(host.extended_frame().is_none(), "a zoomed map stays inside");
    }

    /// A host on map 7 of a 50 x 50 tile map with one parallel event (ID 7)
    /// that adds 1 to a variable and waits 5 ticks; the 320 x 240 screen.
    fn host_with_a_parallel_event() -> EngineHost {
        use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
        use wolf_parsers::{EventCommand, WolfString};
        let command = |command_type, int_args: &[i32]| EventCommand {
            command_type,
            int_args: int_args.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let page = WolfEventPage {
            graphic_tile_id: -1,
            graphic_name: WolfString::default(),
            direction: 2,
            frame: 1,
            opacity: 255,
            render_mode: 0,
            trigger_type: wolf_core::event::TRIGGER_PARALLEL,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3; 3],
            move_type: 0,
            flags: 0x23,
            route_flags: 0,
            route: Vec::new(),
            commands: vec![command(121, &[2_000_000, 1, 0, 0x100]), command(180, &[5])],
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        };
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.map.width = 50;
        host.map.height = 50;
        host.map.events = vec![WolfMapEvent {
            id: 7,
            name: WolfString::new("pulse"),
            x: 1,
            y: 1,
            pages: vec![page],
        }];
        host.events.map_id = 7;
        host.events.reset_actors(&host.map.events);
        host
    }

    #[test]
    fn the_frame_generation_counts_frames_and_changes_of_the_shown_frame() {
        let mut host = host_with_a_parallel_event();
        let first = host.frame_generation();
        host.render();
        assert_eq!(host.frame_generation(), first + 1);
        host.render();
        assert_eq!(host.frame_generation(), first + 2);
        // Nothing but a tick or a read changes the frame: the generation stays.
        host.step();
        let _ = host.shown_frame();
        let _ = host.presentation();
        assert_eq!(host.frame_generation(), first + 2);
        // The frame shown changes without a render when its scale or its shape does.
        host.set_ui_scale(2);
        assert_eq!(host.frame_generation(), first + 3);
        host.set_ui_scale(2);
        assert_eq!(
            host.frame_generation(),
            first + 3,
            "the same scale is no change"
        );
        host.set_extend_aspect(Some(20.0 / 9.0));
        assert_eq!(host.frame_generation(), first + 4);
        host.set_extend_aspect(Some(20.0 / 9.0));
        assert_eq!(host.frame_generation(), first + 4);
        host.render();
        assert_eq!(host.frame_generation(), first + 5);
        // Another host counts from a number of its own: its frame 1 is not this host's.
        let mut other = host_with_a_parallel_event();
        other.render();
        assert_ne!(other.frame_generation(), host.frame_generation());
        assert_ne!(other.frame_generation(), first + 1);
    }

    /// A host with the hero in the middle of a big map, in the second tick of a step to the right
    /// that takes eight.
    fn host_with_a_walking_hero() -> EngineHost {
        let mut host = host_with_a_parallel_event();
        host.player_texture =
            Some(Texture::from_rgba(72, 128, vec![Color::rgb(200, 30, 30); 72 * 128]).unwrap());
        host.clear_color = Color::rgb(10, 10, 60);
        host.player.warp_to(HalfPoint::of_tile(20, 20));
        host.update_camera();
        host.player.begin_step_to(HalfPoint::of_tile(21, 20), 8);
        host.player.advance_step_by(2);
        host
    }

    #[test]
    fn the_render_alpha_draws_the_hero_and_the_camera_further_along_the_step() {
        let mut host = host_with_a_walking_hero();
        let tile = host.tile_size as f32;
        host.set_render_alpha(0.0);
        host.render();
        let at_the_tick = host.shown_frame().clone();
        // A tick moves the hero an eighth of a tile; the camera goes with it.
        let camera =
            |host: &EngineHost, alpha: f32| host.followed_camera(host.camera.clone(), alpha).x;
        let step = camera(&host, 1.0) - camera(&host, 0.0);
        assert!((step - tile / 8.0).abs() < 1e-3, "{step}");
        host.set_render_alpha(1.0);
        host.render();
        let a_tick_on = host.shown_frame().clone();
        assert_ne!(a_tick_on, at_the_tick, "the hero and the map moved");
        // Back at 0.0 the frame is bit for bit the one of the tick, and the camera was never moved.
        let camera_x = host.camera.x;
        host.set_render_alpha(0.0);
        host.render();
        assert_eq!(*host.shown_frame(), at_the_tick);
        assert_eq!(host.camera.x, camera_x);
        // And it is the frame a host that never heard of the alpha draws.
        let mut plain = host_with_a_walking_hero();
        plain.render();
        assert_eq!(*plain.shown_frame(), at_the_tick);
    }

    #[test]
    fn the_render_alpha_is_a_fraction_of_a_tick() {
        let mut host = host_with_a_parallel_event();
        assert_eq!(host.render_alpha(), 0.0);
        for (set, got) in [(0.5, 0.5), (3.0, 1.0), (-1.0, 0.0), (f32::NAN, 0.0)] {
            host.set_render_alpha(set);
            assert_eq!(host.render_alpha(), got, "{set}");
        }
    }

    #[test]
    fn a_camera_between_ticks_does_not_move_the_scroll_state() {
        let mut host = host_with_a_walking_hero();
        // A locked camera stays where it was pinned however far along the step is drawn.
        host.events.world.screen_scroll.lock();
        host.update_camera();
        let pinned = (host.camera.x, host.camera.y);
        let before = host.events.world.screen_scroll;
        host.set_render_alpha(0.75);
        let drawn = host.render_camera();
        assert_eq!((drawn.x, drawn.y), pinned);
        assert_eq!(host.events.world.screen_scroll, before);
    }

    #[test]
    fn the_presented_frame_rate_replaces_the_tick_rate_while_frames_are_shown_between_ticks() {
        let mut host = host_with_a_parallel_event();
        let at = |micros: u64| Duration::from_micros(micros);
        // 60 ticks a second.
        for n in 0..=120u64 {
            host.record_ticks(at(n * 16_667), 1, Duration::from_micros(100));
        }
        assert!((host.overlay_stats(false).fps - 60.0).abs() < 1.5);
        // Presented at 120 a second, the overlay reads that.
        for n in 0..=240u64 {
            host.record_frame_presented(at(n * 8_333));
        }
        let fps = host.overlay_stats(false).fps;
        assert!((fps - 120.0).abs() < 2.0, "{fps}");
        // The front end goes back to a frame a tick (and says no more of them): the tick rate.
        for n in 121..=240u64 {
            host.record_ticks(at(n * 16_667), 1, Duration::from_micros(100));
        }
        assert!((host.overlay_stats(false).fps - 60.0).abs() < 1.5);
    }

    #[test]
    fn audio_telemetry_reaches_the_overlay_and_the_panel() {
        let mut host = host_with_a_parallel_event();
        assert_eq!(host.overlay_stats(false).audio_latency_ms, None);
        let telemetry = AudioTelemetry {
            latency_ms: 17.5,
            buffer_ms: 4.0,
            sample_rate: 48_000,
            burst_frames: 96,
            buffer_frames: 192,
            low_latency: true,
            xruns: 0,
            reopens: 1,
        };
        host.set_audio_telemetry(Some(telemetry));
        assert_eq!(host.overlay_stats(false).audio_latency_ms, Some(17.5));
        let seen = host.with_hud_view(|view| view.audio.telemetry);
        assert_eq!(seen, Some(telemetry));
        host.set_audio_telemetry(None);
        assert_eq!(host.overlay_stats(false).audio_latency_ms, None);
    }

    #[test]
    fn the_scene_dependencies_are_those_of_the_map_on_screen() {
        use wolf_parsers::{EventCommand, WolfString};
        let mut host = host_with_a_parallel_event();
        host.map.events[0].pages[0].graphic_name = WolfString::new("CharaChip/Hero.png");
        host.map.events[0].pages[0].commands.push(EventCommand {
            command_type: 130,
            int_args: vec![-1, 1, 2, 4, 0],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        });
        let deps = host.current_scene_dependencies();
        assert_eq!(deps.transfer_map_ids, [4]);
        assert_eq!(deps.character_sheets, ["CharaChip/Hero.png"]);
        // Another map brings its own.
        host.map.events.clear();
        assert_eq!(
            host.current_scene_dependencies(),
            wolf_core::SceneDependencies::default()
        );
    }

    /// A host on a streamed game whose archive holds map 7 (`Map007.mps`,
    /// a blank map), not fetched yet; the `Rc` is the way to fetch it.
    fn streamed_host() -> (EngineHost, Rc<crate::streaming::StreamingVfs>, Vec<u8>) {
        use crate::sideload::{read_zip_directory, test_support::zip};
        let blank = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/SampleMap.mps"),
        )
        .unwrap();
        let archive = zip(&[
            (b"Data/BasicData/Game.dat", b"game", true),
            (b"Data/MapData/Map007.mps", &blank, true),
        ]);
        let index = crate::streaming::StreamingIndex::new(
            read_zip_directory(&archive).unwrap(),
            archive.len() as u64,
        );
        let vfs = Rc::new(crate::streaming::StreamingVfs::new(Some(index)));
        let mut game = AssetLoader::load_from(None);
        game.files = Some(vfs.clone());
        (EngineHost::new(game), vfs, blank)
    }

    #[test]
    fn a_transfer_to_a_map_still_downloading_waits_for_it() {
        let (mut host, vfs, blank) = streamed_host();
        let at = HalfPoint { x: 6, y: 8 };
        assert_eq!(
            host.transfer_to(7, at),
            Err(TransferError::PendingHydration { map_id: 7 })
        );
        assert_eq!(
            host.pending_transfer(),
            Some(PendingTransfer {
                target_map_id: 7,
                at
            })
        );
        // Nothing moved, and the game holds still while it waits.
        let before = host.tick_count;
        host.step();
        host.step();
        assert_eq!(host.tick_count, before);
        assert_ne!(host.events.map_id, 7);
        assert_eq!(host.resume_pending_transfer(), Ok(false), "not here yet");
        assert!(host.pending_transfer().is_some());

        vfs.insert("MapData/Map007.mps", blank);
        assert_eq!(host.resume_pending_transfer(), Ok(true));
        assert_eq!(host.events.map_id, 7);
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!(host.pending_transfer(), None);
        assert_eq!(host.resume_pending_transfer(), Ok(false), "nothing pending");
        host.step();
        assert_eq!(host.tick_count, before + 1, "the game runs again");
    }

    #[test]
    fn a_map_the_archive_lacks_is_not_waited_for() {
        let (mut host, _, _) = streamed_host();
        assert_eq!(
            host.transfer_to(8, HalfPoint { x: 0, y: 0 }),
            Err(TransferError::MapNotFound { map_id: 8 })
        );
        assert_eq!(host.pending_transfer(), None);
    }

    #[test]
    fn only_a_hero_transfer_waits_and_it_can_be_given_up() {
        let (mut host, _, _) = streamed_host();
        // A loaded save or a return to the title carries on at once.
        assert_eq!(
            host.transfer(7, 1, 1),
            Err(TransferError::PendingHydration { map_id: 7 })
        );
        assert_eq!(host.pending_transfer(), None);
        let _ = host.transfer_to(7, HalfPoint { x: 2, y: 2 });
        assert!(host.pending_transfer().is_some());
        host.cancel_pending_transfer();
        assert_eq!(host.pending_transfer(), None);
    }

    #[test]
    fn a_pending_map_that_cannot_be_read_is_given_up() {
        let (mut host, vfs, _) = streamed_host();
        let _ = host.transfer_to(7, HalfPoint { x: 2, y: 2 });
        vfs.insert("MapData/Map007.mps", b"not a map".to_vec());
        assert_eq!(
            host.resume_pending_transfer(),
            Err(TransferError::MapNotFound { map_id: 7 })
        );
        assert_eq!(host.pending_transfer(), None);
    }

    #[test]
    fn a_transfer_to_the_same_map_keeps_erased_events_erased() {
        let mut host = host_with_a_parallel_event();
        host.events.actors[0].erase(0);
        host.step();
        host.step();
        assert!(host.events.actors[0].is_erased());
        host.transfer_to(7, HalfPoint { x: 6, y: 8 }).unwrap();
        assert!(host.events.actors[0].is_erased(), "no reload");
    }

    #[test]
    fn a_transfer_to_the_same_map_keeps_parallel_events_running() {
        let mut host = host_with_a_parallel_event();
        for _ in 0..3 {
            host.step();
        }
        assert!(host.events.parallel_events.is_running(7));
        let before = host.events.parallel_events.clone();
        host.transfer_to(7, HalfPoint { x: 6, y: 8 }).unwrap();
        assert_eq!(host.events.parallel_events, before, "its wait goes on");
    }

    #[test]
    fn a_transfer_to_the_same_map_keeps_the_pictures() {
        let mut host = host_with_a_parallel_event();
        host.events
            .world
            .pictures
            .apply(wolf_core::picture::PictureCommand {
                ids: (1, 1),
                delay: 0,
                action: wolf_core::picture::PictureAction::Show {
                    source: PictureSource::File("Picture/a.png".to_owned()),
                    change: Default::default(),
                },
            });
        host.transfer_to(7, HalfPoint { x: 6, y: 8 }).unwrap();
        assert_eq!(host.events.world.pictures.len(), 1);
    }

    #[test]
    fn a_transfer_to_the_same_map_recentres_the_camera_on_the_hero() {
        // The UTF-8 3.x game map 187's `130 [-1, 37, 19, -1, 1]`: hero half
        // tile (37, 19) on the 320 x 240 screen puts the camera at (144, 40).
        let mut host = host_with_a_parallel_event();
        host.transfer_to(7, HalfPoint { x: 37, y: 19 }).unwrap();
        assert_eq!((host.camera.x, host.camera.y), (144.0, 40.0));
    }

    #[test]
    fn a_transfer_to_the_same_map_overrides_a_locked_camera_once() {
        use wolf_core::screen::SCROLL_INSTANT;
        let mut host = host_with_a_parallel_event();
        host.player.warp_to(HalfPoint { x: 20, y: 20 });
        host.step();
        host.events
            .world
            .screen_scroll
            .scroll_by(16, 8, SCROLL_INSTANT);
        host.events.world.screen_scroll.lock();
        host.step();
        host.transfer_to(7, HalfPoint { x: 37, y: 19 }).unwrap();
        assert_eq!((host.camera.x, host.camera.y), (144.0, 40.0));
        // The lock goes on from the new place.
        host.player.warp_to(HalfPoint { x: 60, y: 60 });
        host.step();
        assert_eq!((host.camera.x, host.camera.y), (144.0, 40.0));
    }

    #[test]
    fn returning_to_the_title_restarts_the_game_state() {
        // Command 174: variables, pictures, the party and the
        // screen are reset, the hero goes back to the start; the system
        // variables stay.
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let tile_size_variable = host.system_var(118);
        host.events.world.variables.globals.insert(5, 9);
        host.events.world.party.insert(1, "CharaChip/Other.png");
        host.events.world.screen_tone.change([200, 100, 100], 0);
        host.events
            .world
            .screen_scroll
            .scroll_by(16, 16, wolf_core::screen::SCROLL_INSTANT);
        host.player.warp_to(HalfPoint::of_tile(3, 3));
        host.return_to_title();
        assert_eq!(host.events.world.variables.globals.get(&5), None);
        assert_eq!(host.events.world.party, wolf_core::party::Party::default());
        assert!(host.events.world.screen_tone.is_neutral());
        assert_eq!(host.events.world.screen_scroll.offset(), (0, 0));
        assert_eq!(host.system_var(118), tile_size_variable);
        assert_eq!((host.player.tile_x, host.player.tile_y), (10, 7));
    }

    #[test]
    fn warnings_reach_the_installed_sink() {
        let mut game = AssetLoader::load_from(None);
        game.files = Some(Rc::new(MemoryFiles::new()));
        let mut host = EngineHost::new(game);
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        assert!(host.events.world.party.insert(1, "CharaChip/Nope.png"));
        host.step();
        assert_eq!(
            *warnings.borrow(),
            ["leader sprite \"CharaChip/Nope.png\" not found"]
        );
    }

    /// A synthetic host with its warnings silenced.
    fn quiet_host() -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.set_warning_sink(Box::new(|_| {}));
        host
    }

    /// A path for a log file no other test uses.
    fn scratch_log(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch folder");
        dir.join("easywolf_errors.log")
    }

    #[test]
    fn a_fault_keeps_where_and_when_it_happened() {
        let mut host = quiet_host();
        host.events.map_id = 7;
        host.player.tile_x = 3;
        host.player.tile_y = 4;
        host.tick_count = 120;
        host.record_fault(FaultCategory::MissingPicture, "picture \"a.png\" not found");
        host.tick_count = 121;
        host.record_fault(FaultCategory::Hang, "event never ended");
        assert_eq!(
            host.faults(),
            [
                EngineFault {
                    tick: 120,
                    map_id: 7,
                    tile: (3, 4),
                    category: FaultCategory::MissingPicture,
                    message: "picture \"a.png\" not found".to_owned(),
                },
                EngineFault {
                    tick: 121,
                    map_id: 7,
                    tile: (3, 4),
                    category: FaultCategory::Hang,
                    message: "event never ended".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn a_fault_is_also_warned_of() {
        let mut host = quiet_host();
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        host.record_fault(FaultCategory::ScriptError, "map transfer skipped");
        assert_eq!(*warnings.borrow(), ["map transfer skipped"]);
    }

    #[test]
    fn the_engine_records_what_it_cannot_find() {
        let (mut host, _) = host_with_sheets(&[]);
        host.events.actors[0].sprite = Some("CharaChip/Nope.png".to_owned());
        host.step();
        let faults = host.faults();
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0].category, FaultCategory::MissingSprite);
        assert_eq!(faults[0].tick, 1);
        assert_eq!(
            faults[0].message,
            "character sprite \"CharaChip/Nope.png\" not found"
        );
        host.step();
        assert_eq!(host.faults().len(), 1, "a sheet is only looked for once");
    }

    #[test]
    fn audio_errors_become_faults() {
        struct BrokenAudio(RefCell<Vec<String>>);
        impl AudioEngine for BrokenAudio {
            fn play_sound(&self, _sound: &wolf_core::audio::SoundEffect) {}
            fn play_bgm(&self, _bgm: &wolf_core::audio::BgmTrack) {}
            fn stop_bgm(&self) {}
            fn take_errors(&self) -> Vec<String> {
                std::mem::take(&mut *self.0.borrow_mut())
            }
        }
        let mut host = quiet_host();
        host.set_audio(Box::new(BrokenAudio(RefCell::new(vec![
            "cannot play SE/Boom.ogg: not found".to_owned(),
        ]))));
        host.step();
        host.step();
        let faults = host.faults();
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0].category, FaultCategory::MissingAudio);
        assert_eq!(faults[0].message, "cannot play SE/Boom.ogg: not found");
    }

    #[test]
    fn faults_are_appended_to_the_error_log() {
        let path = scratch_log("append");
        drop(std::fs::remove_file(&path));
        let mut host = quiet_host();
        host.error_log_path = Some(path.clone());
        assert!(!path.exists(), "nothing is written before a fault");
        host.events.map_id = 12;
        host.player.tile_x = 5;
        host.player.tile_y = 6;
        host.tick_count = 42;
        host.record_fault(FaultCategory::SkippedOpcode, "skipped command 999");
        host.tick_count = 43;
        host.record_fault(FaultCategory::MissingAudio, "cannot play SE/Boom.ogg");
        let text = std::fs::read_to_string(&path).expect("the log was created");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text:?}");
        // `[YYYY-MM-DDTHH:MM:SSZ] ` precedes the rest of the line.
        let (stamp, rest) = lines[0].split_at(23);
        assert!(
            stamp.starts_with("[20") && stamp.ends_with("Z] "),
            "{stamp:?}"
        );
        assert_eq!(
            rest,
            "[Tick 42] [Map 12 at (5, 6)] [SkippedOpcode] skipped command 999"
        );
        assert!(
            lines[1]
                .ends_with("[Tick 43] [Map 12 at (5, 6)] [MissingAudio] cannot play SE/Boom.ogg"),
            "{text:?}"
        );
        // A later run appends to the same ledger.
        let mut again = quiet_host();
        again.error_log_path = Some(path.clone());
        again.record_fault(FaultCategory::Hang, "event never ended");
        let text = std::fs::read_to_string(&path).expect("the log");
        assert_eq!(text.lines().count(), 3);
        drop(std::fs::remove_dir_all(path.parent().expect("a folder")));
    }

    #[test]
    fn an_unwritable_error_log_is_given_up_on_with_a_warning() {
        let mut host = quiet_host();
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        // A folder that does not exist cannot hold the file.
        host.error_log_path = Some(scratch_log("gone").with_file_name("nowhere/x.log"));
        host.record_fault(FaultCategory::Hang, "first");
        host.record_fault(FaultCategory::Hang, "second");
        assert_eq!(host.error_log_path, None);
        let warnings = warnings.borrow();
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[1].starts_with("error log "), "{warnings:?}");
        assert_eq!(host.faults().len(), 2);
    }

    #[test]
    fn timestamps_are_utc_dates() {
        assert_eq!(utc_timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_timestamp(1_761_696_000 + 3_723), "2025-10-29T01:02:03Z");
    }

    /// A host with one event and the warnings it gives, on files holding
    /// `sheets` as `CharaChip` PNGs.
    fn host_with_sheets(sheets: &[&str]) -> (EngineHost, Rc<RefCell<Vec<String>>>) {
        let mut files = MemoryFiles::new();
        for sheet in sheets {
            files.insert(sheet, sheet_png(96, 128));
        }
        let mut host = host_with_a_parallel_event();
        host.files = Some(Rc::new(files));
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        (host, warnings)
    }

    #[test]
    fn a_sheet_set_by_route_44_on_an_event_is_loaded() {
        let (mut host, warnings) = host_with_sheets(&["CharaChip/Swapped.png"]);
        host.events.actors[0].sprite = Some("CharaChip/Swapped.png".to_owned());
        assert!(!host.event_textures.contains_key("CharaChip/Swapped.png"));
        host.step();
        assert!(host.event_textures.contains_key("CharaChip/Swapped.png"));
        assert!(host.missing_sprites().is_empty());
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
    }

    #[test]
    fn a_sheet_set_by_route_44_on_the_hero_is_loaded() {
        let (mut host, warnings) = host_with_sheets(&["CharaChip/Disguise.png"]);
        host.events.hero.sprite = Some("CharaChip/Disguise.png".to_owned());
        host.load_event_sheets();
        assert!(host.event_textures.contains_key("CharaChip/Disguise.png"));
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
    }

    #[test]
    fn a_missing_character_sheet_is_recorded_and_reported_once() {
        let (mut host, warnings) = host_with_sheets(&[]);
        host.events.actors[0].sprite = Some("CharaChip/Nope.png".to_owned());
        host.step();
        host.step();
        assert_eq!(
            *warnings.borrow(),
            ["character sprite \"CharaChip/Nope.png\" not found"]
        );
        assert!(host.missing_sprites().contains("CharaChip/Nope.png"));
        assert!(!host.event_textures.contains_key("CharaChip/Nope.png"));
    }

    #[test]
    fn a_page_graphic_the_map_load_missed_is_reported() {
        use wolf_parsers::WolfString;
        let (mut host, warnings) = host_with_sheets(&[]);
        host.map.events[0].pages[0].graphic_name = WolfString::new("CharaChip/Gone.png");
        host.step();
        assert_eq!(
            *warnings.borrow(),
            ["character sprite \"CharaChip/Gone.png\" not found"]
        );
        assert!(host.missing_sprites().contains("CharaChip/Gone.png"));
    }

    #[test]
    fn transfers_read_maps_from_the_files() {
        let mut files = MemoryFiles::new();
        let blank = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/SampleMap.mps"),
        )
        .unwrap();
        files.insert("MapData/Map007.mps", blank);
        let mut game = AssetLoader::load_from(None);
        game.files = Some(Rc::new(files));
        let mut host = EngineHost::new(game);
        assert_eq!(host.transfer(7, 3, 4), Ok(()));
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!(host.events.map_id, 7);
        assert_eq!(
            host.transfer(8, 0, 0),
            Err(TransferError::MapNotFound { map_id: 8 })
        );
    }

    #[test]
    fn fonts_of_the_data_folder_fill_the_slots_game_dat_names() {
        use crate::assets::GameFonts;
        use wolf_render::test_font::synthetic_font;
        let mut files = MemoryFiles::new();
        files.insert("Custom.ttf", synthetic_font("Custom Sans"));
        files.insert("Bold.otf", synthetic_font("Custom Bold"));
        let mut game = AssetLoader::load_from(None);
        game.files = Some(Rc::new(files));
        game.fonts = GameFonts {
            base_size: 20,
            names: ["Custom Sans", "Custom Bold", "Not Installed", ""].map(str::to_owned),
        };
        let host = EngineHost::new(game);
        let fonts = host.fonts.borrow();
        assert_eq!(fonts.base_size(), 20);
        assert_eq!(fonts.loaded_slots(), [0, 1]);
        assert_eq!(fonts.font_name(1), Some("Custom Bold"));
        assert_eq!(host.font_name(2), "Not Installed");
        assert_eq!(host.font_name(9), "");
    }

    #[test]
    fn games_start_at_the_default_base_size_without_fonts() {
        let host = EngineHost::new(AssetLoader::load_from(None));
        assert_eq!(host.fonts.borrow().base_size(), 16);
        assert!(host.fonts.borrow().loaded_slots().is_empty());
    }

    #[test]
    fn the_line_break_follows_system_variable_158() {
        use wolf_core::system_info::LineSpacing;
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.fonts
            .borrow_mut()
            .set_line_spacing(LineSpacing::GameDat {
                tile: 16,
                legacy: false,
            });
        let break_px = |host: &EngineHost| {
            let fonts = host.fonts.borrow();
            fonts.line_spacing_px(fonts.message_line_spacing(2), 2)
        };
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_LINE_SPACING, 3);
        host.step();
        assert_eq!(break_px(&host), 6, "trunc(4 * 3 / 2)");
        // Whatever sets the variable (events cannot: it is read-only to them),
        // the next break moves by the new amount.
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_LINE_SPACING, 5);
        host.render();
        assert_eq!(break_px(&host), 10, "trunc(4 * 5 / 2)");
    }

    /// A host with the mouse allowed on windows, two choices open.
    fn mouse_choices() -> EngineHost {
        choices_open(&["Full recovery", "Do nothing"])
    }

    /// A host with the mouse allowed on windows and the choices `texts` open.
    fn choices_open(texts: &[&str]) -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let choices = EventCommand {
            command_type: 102,
            int_args: vec![0x10 | i32::try_from(texts.len()).unwrap()],
            branch_depth: 0,
            str_args: texts.iter().map(|text| WolfString::new(*text)).collect(),
            route: None,
        };
        let end = EventCommand {
            command_type: 499,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[choices, end]);
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
        host.step();
        assert!(host.events.interpreter.choices().is_some());
        host
    }

    /// The point in the middle of shown row `row` of the choice window.
    fn row_center(host: &EngineHost, row: usize) -> (i32, i32) {
        let hit = host.choice_hit_layout().expect("a choice window is open");
        let row = hit.rows[row];
        let margin_y = host.system_var(SYSTEM_CHOICE_MARGIN_Y);
        (
            hit.x + hit.width / 2,
            hit.y + margin_y + row.offset + row.height / 2,
        )
    }

    fn mouse_at((x, y): (i32, i32), left: bool) -> InputSnapshot {
        InputSnapshot {
            mouse: wolf_core::input::MouseState {
                x,
                y,
                left,
                ..wolf_core::input::MouseState::NONE
            },
            ..InputSnapshot::default()
        }
    }

    #[test]
    fn the_codes_of_a_choice_are_neither_measured_nor_hit() {
        // a v2.x Wolf game's `\c[\self[6]]GALLERY`: the window, the mouse's rows and the width they
        // hit are those of the word alone.
        let coded = choices_open(&["Start", "\\c[2]Load", "\\c[\\self[6]]GALLERY"]);
        let plain = choices_open(&["Start", "Load", "GALLERY"]);
        assert_eq!(coded.choice_hit_layout(), plain.choice_hit_layout());
        let prompt = coded.events.interpreter.choices().unwrap();
        assert_eq!(prompt.options, ["Start", "Load", "GALLERY"]);
    }

    #[test]
    fn a_choice_row_is_drawn_in_the_color_its_code_names() {
        let red = Color::rgb(255, 0, 0);
        let mut host = choices_open(&["\\c[1]Aaa", "Bbb"]);
        host.window_skin.text_colors = vec![Color::WHITE, red];
        host.render();
        let hit = host.choice_hit_layout().unwrap();
        let margin_y = host.system_var(SYSTEM_CHOICE_MARGIN_Y);
        let fb = host.presentation();
        let count = |row: usize, color: Color| {
            let top = u32::try_from(hit.y + margin_y + hit.rows[row].offset).unwrap();
            let height = u32::try_from(hit.rows[row].height).unwrap();
            (top..top + height)
                .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
                .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
                .count()
        };
        assert!(count(0, red) > 0, "the first row is red");
        assert_eq!(count(1, red), 0, "the second row is not");
        assert!(count(1, Color::WHITE) > 0, "it is in the default color");
    }

    #[test]
    fn the_mouse_hovers_the_choice_row_it_is_over() {
        let mut host = mouse_choices();
        let second = row_center(&host, 1);
        host.input = mouse_at(second, false);
        host.step();
        assert_eq!(host.events.interpreter.choices().map(|p| p.cursor), Some(1));
        host.input = mouse_at(row_center(&host, 0), false);
        host.step();
        assert_eq!(host.events.interpreter.choices().map(|p| p.cursor), Some(0));
    }

    #[test]
    fn a_click_answers_the_row_under_the_mouse() {
        let mut host = mouse_choices();
        host.input = mouse_at(row_center(&host, 1), true);
        host.step();
        assert_eq!(host.events.interpreter.choices(), None);
    }

    #[test]
    fn the_mouse_is_ignored_while_system_variable_73_is_0() {
        let mut host = mouse_choices();
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 0);
        host.input = mouse_at(row_center(&host, 1), true);
        host.step();
        assert_eq!(host.events.interpreter.choices().map(|p| p.cursor), Some(0));
    }

    /// `mouse_choices` for a game that leaves variable 73 at 0, the tap
    /// assist on, with a prompt that has a cancel case (`header` 0x32).
    fn assisted_choices(header: i32) -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let choices = EventCommand {
            command_type: 102,
            int_args: vec![header],
            branch_depth: 0,
            str_args: vec![
                WolfString::new("Full recovery"),
                WolfString::new("Do nothing"),
            ],
            route: None,
        };
        let end = EventCommand {
            command_type: 499,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[choices, end]);
        host.tap_assist = true;
        host.step();
        assert!(host.events.interpreter.choices().is_some());
        host
    }

    fn cursor(host: &EngineHost) -> Option<usize> {
        host.events
            .interpreter
            .choices()
            .map(|prompt| prompt.cursor)
    }

    /// A message open and typed out, the tap assist on.
    fn assisted_message() -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let message = EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new("Welcome, traveller!")],
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[message]);
        host.tap_assist = true;
        for _ in 0..100 {
            host.step();
        }
        assert!(host.events.shown_message().is_some_and(|m| m.is_complete()));
        host
    }

    fn middle_of_the_message(host: &EngineHost) -> (i32, i32) {
        let (left, top, width, height) = host.message_window_box().expect("a message is shown");
        (left + width / 2, top + height / 2)
    }

    #[test]
    fn a_tap_on_a_choice_row_moves_the_cursor_there_and_confirms() {
        let mut host = assisted_choices(0x32);
        let row = row_center(&host, 1);
        assert!(host.assist_tap(Tap::One(row)));
        assert_eq!(cursor(&host), Some(1), "the cursor is on the tapped row");
        host.step();
        assert_eq!(host.events.interpreter.choices(), None, "answered");
    }

    #[test]
    fn a_tap_outside_the_choice_window_does_nothing() {
        let mut host = assisted_choices(0x32);
        assert!(!host.assist_tap(Tap::One((3, 3))));
        host.step();
        assert_eq!(cursor(&host), Some(0));
    }

    /// `assisted_choices` with three options, so the cursor has a row above and below.
    fn drag_choices(header: i32) -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let choices = EventCommand {
            command_type: 102,
            int_args: vec![header],
            branch_depth: 0,
            str_args: vec![
                WolfString::new("First"),
                WolfString::new("Second"),
                WolfString::new("Third"),
            ],
            route: None,
        };
        let end = EventCommand {
            command_type: 499,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[choices, end]);
        host.tap_assist = true;
        for _ in 0..4 {
            host.step();
        }
        assert!(host.events.interpreter.choices().is_some());
        host
    }

    /// A finger as a front end feeds it: 3 window pixels to the millimetre and a view that is the
    /// game's own size, so a swipe step is 24 game pixels.
    struct Finger {
        pointer: PointerInput,
    }

    impl Finger {
        fn at(host: &mut EngineHost, (x, y): (i32, i32)) -> Self {
            let mut pointer = PointerInput::new();
            pointer.set_pixels_per_mm(3.0);
            let mut finger = Self { pointer };
            finger.pointer.touch_start(1, Self::point(x, y));
            host.assist_drag(&mut finger.pointer);
            finger.frame(host);
            finger
        }

        fn point(x: i32, y: i32) -> Option<crate::pointer::MappedPoint> {
            Some(crate::pointer::MappedPoint {
                position: (x, y),
                inside: true,
            })
        }

        /// One 60 Hz frame: the clock, one tick.
        fn frame(&mut self, host: &mut EngineHost) {
            self.pointer.advance(Duration::from_micros(16_700));
            host.step();
            self.pointer.end_frame();
        }

        /// The finger moves to `to`: one move, one `assist_drag`, one frame.
        fn move_to(&mut self, host: &mut EngineHost, (x, y): (i32, i32)) {
            self.pointer.touch_move(1, Self::point(x, y));
            host.assist_drag(&mut self.pointer);
            self.frame(host);
        }

        /// The finger travels to `to` in steps of at most `px` a frame.
        fn drag_to(&mut self, host: &mut EngineHost, to: (i32, i32), px: i32) {
            let from = self.pointer.dragging().unwrap_or(to);
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            let frames = (dx.abs().max(dy.abs()) / px).max(1);
            for frame in 1..=frames {
                self.move_to(
                    host,
                    (from.0 + dx * frame / frames, from.1 + dy * frame / frames),
                );
            }
        }

        fn lift(&mut self, host: &mut EngineHost) {
            self.pointer.touch_end(1);
            host.assist_drag(&mut self.pointer);
            if let Some(tap) = self.pointer.take_tap() {
                host.assist_tap(tap);
            }
            for _ in 0..8 {
                self.frame(host);
            }
        }
    }

    /// A point `by` pixels below the last row (negative: above the first) in the window's column.
    fn off_the_rows(host: &EngineHost, below: bool, by: i32) -> (i32, i32) {
        let hit = host.choice_hit_layout().expect("a choice window is open");
        let (x, _) = row_center(host, 0);
        let last = hit.rows.last().expect("rows");
        let y = if below {
            hit.y + last.offset + last.height + by
        } else {
            hit.y + hit.rows[0].offset - by
        };
        (x, y)
    }

    #[test]
    fn a_drag_over_the_next_row_moves_the_cursor_and_never_confirms() {
        let mut host = drag_choices(0x33);
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        let to = row_center(&host, 1);
        finger.drag_to(&mut host, to, 2);
        assert_eq!(cursor(&host), Some(1), "the cursor follows the finger");
        finger.lift(&mut host);
        assert_eq!(cursor(&host), Some(1), "lifting leaves it");
        assert!(host.events.interpreter.choices().is_some(), "no Confirm");
    }

    /// A mouse as a desktop or browser front end feeds it: one move or button, one `assist_drag`,
    /// one frame.
    struct Mouse {
        pointer: PointerInput,
    }

    impl Mouse {
        fn new() -> Self {
            let mut pointer = PointerInput::new();
            pointer.set_pixels_per_mm(3.0);
            Self { pointer }
        }

        fn frame(&mut self, host: &mut EngineHost) {
            self.pointer.advance(Duration::from_micros(16_700));
            host.step();
            self.pointer.end_frame();
        }

        fn move_to(&mut self, host: &mut EngineHost, (x, y): (i32, i32)) {
            self.pointer.cursor(Finger::point(x, y));
            host.assist_drag(&mut self.pointer);
            self.frame(host);
        }

        fn button(&mut self, host: &mut EngineHost, bit: u16, pressed: bool, at: (i32, i32)) {
            self.pointer.button(bit, pressed, Finger::point(at.0, at.1));
            host.assist_drag(&mut self.pointer);
            if !pressed && let Some(tap) = self.pointer.take_tap() {
                host.assist_tap(tap);
            }
            self.frame(host);
        }

        fn click(&mut self, host: &mut EngineHost, at: (i32, i32)) {
            self.button(host, crate::pointer::POINTER_LEFT, true, at);
            self.button(host, crate::pointer::POINTER_LEFT, false, at);
            for _ in 0..8 {
                self.frame(host);
            }
        }
    }

    #[test]
    fn hovering_the_mouse_over_a_row_moves_the_cursor_silently_and_clicking_confirms_it() {
        let mut host = drag_choices(0x33);
        host.events.take_sounds();
        let mut mouse = Mouse::new();
        let (second, third) = (row_center(&host, 1), row_center(&host, 2));
        mouse.move_to(&mut host, second);
        assert_eq!(cursor(&host), Some(1), "the hovered row is selected");
        mouse.move_to(&mut host, third);
        assert_eq!(cursor(&host), Some(2));
        assert_eq!(host.events.take_sounds(), Vec::new(), "a hover is silent");
        assert_eq!(
            host.take_haptics(),
            0,
            "no finger or button, no haptic tick"
        );
        assert!(host.events.interpreter.choices().is_some(), "no Confirm");
        mouse.move_to(&mut host, second);
        mouse.click(&mut host, second);
        assert_eq!(host.events.interpreter.choices(), None, "the click answers");
    }

    /// A settings screen no map can be built for, with the mouse hovering over it and the
    /// failure recorded.
    fn failed_hover() -> (EngineHost, Mouse) {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.touch_navigation = true;
        host.tap_assist = true;
        host.probe_taps = true;
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        let screen = crate::probe::tests::Screen::value_screen(3);
        host.events.interpreter.start(scope, &screen.commands());
        run(&mut host, 8);
        assert!(host.script_ui_active());
        let mut mouse = Mouse::new();
        for _ in 0..40 {
            mouse.move_to(&mut host, (40, 11));
            if matches!(host.touch_map, TouchMap::Failed { .. }) {
                break;
            }
        }
        assert!(matches!(host.touch_map, TouchMap::Failed { .. }));
        assert!(host.failed_probe_root.is_some(), "the failure is noted");
        (host, mouse)
    }

    /// The screen's pictures change kind: the failed map is dropped, as `advance_touch_map` does.
    fn drop_the_map(host: &mut EngineHost) {
        host.touch_map = TouchMap::None;
        host.drag = DragMode::Idle;
    }

    #[test]
    fn a_hover_does_not_probe_again_while_the_cooldown_of_a_failed_probe_runs() {
        let (mut host, mut mouse) = failed_hover();
        drop_the_map(&mut host);
        for _ in 0..10 {
            mouse.move_to(&mut host, (40, 11));
            assert!(
                matches!(host.touch_map, TouchMap::None),
                "no probe was started"
            );
            drop_the_map(&mut host);
        }
        // The cooldown runs out, and the next hover probes.
        run(
            &mut host,
            usize::try_from(FAILED_PROBE_COOLDOWN_TICKS).unwrap(),
        );
        assert_eq!(host.failed_probe_root, None);
        mouse.move_to(&mut host, (40, 11));
        assert!(!matches!(host.touch_map, TouchMap::None), "probed again");
    }

    #[test]
    fn a_tap_ends_the_cooldown_of_a_failed_probe_at_once() {
        let (mut host, mut mouse) = failed_hover();
        drop_the_map(&mut host);
        assert!(host.assist_tap(Tap::One((40, 11))));
        assert_eq!(host.failed_probe_root, None);
        mouse.move_to(&mut host, (40, 11));
        assert!(!matches!(host.touch_map, TouchMap::None));
    }

    #[test]
    fn a_key_press_ends_the_cooldown_of_a_failed_probe_at_once() {
        let (mut host, _) = failed_hover();
        host.input.down = true;
        host.step();
        assert_eq!(host.failed_probe_root, None);
    }

    #[test]
    fn a_hover_over_a_screen_with_an_ignored_or_waiting_drag_keeps_its_place() {
        // Not a script screen (the keys are not awaited): the drag's state is kept while the
        // screen is the same one, whichever way it was read.
        for mode in [DragMode::Waiting, DragMode::Ignored] {
            let mut host = EngineHost::new(AssetLoader::load_from(None));
            host.touch_map = TouchMap::Failed {
                screen: ScreenSignature::of(&host.events),
            };
            host.drag = mode;
            let mut mouse = Mouse::new();
            mouse.pointer.cursor(Finger::point(30, 40));
            host.assist_drag(&mut mouse.pointer);
            assert_eq!(host.drag, mode);
            assert_eq!(host.drag_at, Some((30, 40)));
        }
    }

    #[test]
    fn hovering_outside_the_rows_presses_nothing() {
        let mut host = drag_choices(0x33);
        let mut mouse = Mouse::new();
        let first = row_center(&host, 0);
        mouse.move_to(&mut host, first);
        let below = off_the_rows(&host, true, 40);
        let settings = ChoiceHitSettings::of(&host.events.world.variables);
        let hit = host.choice_hit_layout().expect("a choice window is open");
        assert_eq!(hit.option_at(below, settings), None, "below every row");
        for frame in 0..200 {
            mouse.move_to(&mut host, (below.0, below.1 + frame % 20));
        }
        assert_eq!(cursor(&host), Some(0), "stepping by distance is a drag's");
        assert_eq!(host.take_haptics(), 0);
    }

    #[test]
    fn a_pressed_mouse_follows_the_rows_and_a_slide_to_another_row_is_no_click() {
        let mut host = drag_choices(0x33);
        let mut mouse = Mouse::new();
        let (first, third) = (row_center(&host, 0), row_center(&host, 2));
        mouse.button(&mut host, crate::pointer::POINTER_LEFT, true, first);
        let mut at = first;
        while at != third {
            at.1 += (third.1 - at.1).clamp(-2, 2);
            mouse.move_to(&mut host, at);
        }
        assert_eq!(
            cursor(&host),
            Some(2),
            "the cursor follows the pressed mouse"
        );
        assert!(host.take_haptics() >= 1, "a button down ticks");
        mouse.button(&mut host, crate::pointer::POINTER_LEFT, false, third);
        for _ in 0..8 {
            mouse.frame(&mut host);
        }
        assert_eq!(cursor(&host), Some(2), "lifting leaves it");
        assert!(host.events.interpreter.choices().is_some(), "no Confirm");
    }

    #[test]
    fn a_press_that_slides_from_a_row_to_the_next_inside_the_slop_selects_it_without_a_tap() {
        let mut host = drag_choices(0x33);
        let hit = host.choice_hit_layout().expect("a choice window is open");
        let margin_y = host.system_var(SYSTEM_CHOICE_MARGIN_Y);
        let x = hit.x + hit.width / 2;
        let row_top = |row: usize| hit.y + margin_y + hit.rows[row].offset;
        let bottom_of_first = (x, row_top(0) + hit.rows[0].height - 1);
        let top_of_second = (x, row_top(1));
        assert!(
            top_of_second.1 - bottom_of_first.1 <= crate::pointer::TAP_SLOP,
            "the two points are one tap's wander apart"
        );
        let mut finger = Finger::at(&mut host, bottom_of_first);
        assert_eq!(cursor(&host), Some(0));
        finger.move_to(&mut host, top_of_second);
        assert_eq!(cursor(&host), Some(1), "the slide selects the new row");
        finger.lift(&mut host);
        assert_eq!(cursor(&host), Some(1));
        assert!(
            host.events.interpreter.choices().is_some(),
            "lifting after a slide confirms nothing"
        );
    }

    #[test]
    fn touching_down_on_a_row_selects_it_before_the_finger_has_dragged_a_slop_and_lifting_confirms()
    {
        let mut host = drag_choices(0x33);
        let third = row_center(&host, 2);
        let mut finger = Finger::at(&mut host, third);
        assert_eq!(cursor(&host), Some(2), "selected on touch-down");
        assert_eq!(host.take_haptics(), 1, "one tick for the move");
        finger.lift(&mut host);
        assert_eq!(
            host.events.interpreter.choices(),
            None,
            "a tap on the row answers"
        );
    }

    #[test]
    fn a_drag_over_a_row_plays_no_cursor_sound() {
        let mut host = drag_choices(0x33);
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        host.events.take_sounds();
        let to = row_center(&host, 2);
        finger.drag_to(&mut host, to, 2);
        assert_eq!(cursor(&host), Some(2));
        assert_eq!(host.events.take_sounds(), Vec::new(), "a hover is silent");
    }

    #[test]
    fn a_drag_below_the_last_row_presses_nothing() {
        let mut host = drag_choices(0x33);
        let from = row_center(&host, 2);
        let mut finger = Finger::at(&mut host, from);
        let start = off_the_rows(&host, true, 4);
        finger.drag_to(&mut host, start, 2);
        host.take_haptics();
        // 3 s of travel straight down in empty space: a thumb there does not scroll the window.
        for frame in 1..=180 {
            finger.move_to(&mut host, (start.0, start.1 + frame));
            assert_eq!(cursor(&host), Some(2), "frame {frame}");
        }
        for _ in 0..8 {
            finger.frame(&mut host);
        }
        assert_eq!(cursor(&host), Some(2));
        assert_eq!(host.take_haptics(), 0);
    }

    #[test]
    fn a_drag_above_the_first_row_presses_nothing() {
        let mut host = drag_choices(0x33);
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        let start = off_the_rows(&host, false, 4);
        finger.drag_to(&mut host, start, 2);
        host.take_haptics();
        for frame in 1..=120 {
            finger.move_to(&mut host, (start.0, start.1 - frame));
            assert_eq!(cursor(&host), Some(0), "frame {frame}");
        }
        for _ in 0..8 {
            finger.frame(&mut host);
        }
        assert_eq!(cursor(&host), Some(0));
        assert_eq!(host.take_haptics(), 0);
    }

    #[test]
    fn a_three_second_up_and_down_drag_never_stops_following() {
        let mut host = drag_choices(0x33);
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        let top = off_the_rows(&host, false, crate::pointer::TAP_SLOP);
        let bottom = off_the_rows(&host, true, crate::pointer::TAP_SLOP);
        finger.drag_to(&mut host, top, 2);
        let mut changes = 0;
        let mut last = cursor(&host);
        // Three sweeps of the whole column and back, past 3 s at 60 Hz.
        for _ in 0..3 {
            for target in [bottom, top] {
                let from = finger.pointer.dragging().expect("still dragging");
                let frames = 40;
                for frame in 1..=frames {
                    let y = from.1 + (target.1 - from.1) * frame / frames;
                    finger.move_to(&mut host, (from.0, y));
                    if cursor(&host) != last {
                        changes += 1;
                        last = cursor(&host);
                    }
                }
            }
        }
        assert!(finger.pointer.dragging().is_some(), "not a long press");
        assert!(changes >= 12, "the cursor followed all along: {changes}");
        finger.lift(&mut host);
        assert!(host.events.interpreter.choices().is_some(), "no Confirm");
    }

    #[test]
    fn a_drag_that_starts_outside_the_window_snaps_to_the_row_it_enters() {
        let mut host = drag_choices(0x33);
        let mut finger = Finger::at(&mut host, (2, 2));
        let to = row_center(&host, 2);
        finger.drag_to(&mut host, to, 3);
        assert_eq!(cursor(&host), Some(2));
        finger.lift(&mut host);
        assert!(host.events.interpreter.choices().is_some());
    }

    #[test]
    fn horizontal_swipes_press_nothing_on_a_choice_window() {
        let mut host = drag_choices(0x33);
        let start = off_the_rows(&host, true, 60);
        let mut finger = Finger::at(&mut host, start);
        finger.drag_to(&mut host, (start.0 + 150, start.1), 2);
        finger.drag_to(&mut host, (start.0 - 150, start.1), 2);
        finger.lift(&mut host);
        assert_eq!(cursor(&host), Some(0));
        assert_eq!(host.take_haptics(), 0);
    }

    #[test]
    fn the_drag_does_nothing_new_with_the_tap_assist_off_or_the_mouse_on_windows() {
        let mut host = drag_choices(0x33);
        host.tap_assist = false;
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        let to = row_center(&host, 2);
        finger.drag_to(&mut host, to, 2);
        let to = off_the_rows(&host, true, 80);
        finger.drag_to(&mut host, to, 2);
        assert_eq!(cursor(&host), Some(0), "tap assist off");

        let mut host = drag_choices(0x33);
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        let to = row_center(&host, 2);
        finger.drag_to(&mut host, to, 2);
        let to = off_the_rows(&host, true, 80);
        finger.drag_to(&mut host, to, 2);
        assert_eq!(cursor(&host), Some(0), "variable 73 is 1");
        assert_eq!(host.take_haptics(), 0);
    }

    #[test]
    fn a_haptic_tick_for_each_cursor_change_and_none_for_a_drag_over_the_same_row() {
        let mut host = drag_choices(0x33);
        host.take_haptics();
        let center = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, center);
        finger.drag_to(&mut host, (center.0 + 30, center.1), 2);
        finger.drag_to(&mut host, (center.0 - 30, center.1 + 2), 2);
        assert_eq!(cursor(&host), Some(0));
        assert_eq!(host.take_haptics(), 0, "the same row: nothing changed");
        let to = row_center(&host, 1);
        finger.drag_to(&mut host, to, 2);
        assert_eq!(host.take_haptics(), 1, "one change");
        let to = row_center(&host, 2);
        finger.drag_to(&mut host, to, 2);
        assert_eq!(host.take_haptics(), 1, "another");
    }

    #[test]
    fn a_tap_on_a_row_and_the_two_finger_cancel_work_as_before_the_drag_existed() {
        let mut host = drag_choices(0x33);
        assert!(host.assist_tap(Tap::One(row_center(&host, 1))));
        host.step();
        assert_eq!(host.events.interpreter.choices(), None, "a tap answers");
        let mut host = drag_choices(0x33);
        assert!(host.assist_tap(Tap::Two));
        host.step();
        assert_eq!(host.events.interpreter.choices(), None, "a Cancel answers");
    }

    /// A corner of the screen well outside the message window.
    fn far_from_the_message(host: &EngineHost) -> (i32, i32) {
        let (left, top, width, height) = host.message_window_box().expect("a message is shown");
        let far = (0, 0);
        assert!(
            !((left..left + width).contains(&far.0) && (top..top + height).contains(&far.1)),
            "the corner is off the message"
        );
        far
    }

    #[test]
    fn a_tap_anywhere_closes_a_shown_message() {
        let mut host = assisted_message();
        assert!(host.assist_tap(Tap::One(far_from_the_message(&host))));
        host.step();
        assert_eq!(host.events.shown_message(), None, "closed by the press");
        let mut host = assisted_message();
        assert!(host.assist_tap(Tap::One(middle_of_the_message(&host))));
        host.step();
        assert_eq!(host.events.shown_message(), None, "the box still works");
    }

    #[test]
    fn a_tap_with_no_message_shown_is_the_mouses_alone() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.tap_assist = true;
        assert!(!host.assist_tap(Tap::One((0, 0))));
        assert_eq!(host.assist_pulse, (false, false));
    }

    /// A host whose game has one parallel common event, running while V[9] is 0, that reads the
    /// mouse's left button (command 123, device 3).
    fn mouse_reading_game() -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let read = EventCommand {
            command_type: 123,
            int_args: vec![2_000_000, 0x20310],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let reader = wolf_parsers::CommonEvent {
            id: 1,
            // Parallel (2), and while the variable equals the value (2).
            condition_flags: 0x22,
            condition_variable: 2_000_009,
            condition_value: 0,
            arg_num_count: 0,
            arg_str_count: 0,
            name: WolfString::new("Reader"),
            commands: vec![read],
            description: WolfString::default(),
            memo: WolfString::default(),
            arg_names: Vec::new(),
            spec_modes: Vec::new(),
            manual_option_strings: Vec::new(),
            manual_option_values: Vec::new(),
            arg_num_default_values: vec![0, 1, 2, 3, 4],
            color: 0,
            cself_names: Vec::new(),
            return_var_name: WolfString::default(),
            return_value: None,
        };
        host.events.world.common_events = wolf_core::CommonEvents::new(&[reader]);
        host
    }

    /// Lets the game read the mouse (`true`) or not (`false`) from the next tick on.
    fn game_reads_mouse(host: &mut EngineHost, reads: bool) {
        let scope = wolf_core::EventScope {
            map_id: host.events.map_id,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events
            .world
            .variables
            .set_int(scope, 2_000_009, i32::from(!reads));
    }

    /// Presses the left button for one tick, then lets go; whether the host started a tap walk.
    fn host_taps(host: &mut EngineHost) -> bool {
        host.input.mouse.left = true;
        host.step();
        let walked = host.tap_ring.take().is_some();
        host.cancel_tap_to_walk();
        host.input.mouse.left = false;
        host.step();
        walked
    }

    #[test]
    fn a_game_that_never_reads_the_mouse_leaves_the_tap_walk_alone() {
        let mut host = mouse_reading_game();
        game_reads_mouse(&mut host, false);
        run(&mut host, 5);
        assert!(!host.events.world.mouse_polled);
        assert!(host_taps(&mut host));
    }

    #[test]
    fn the_tap_walk_steps_aside_while_a_game_reads_the_mouse_and_returns_after_the_hold() {
        let mut host = mouse_reading_game();
        game_reads_mouse(&mut host, true);
        run(&mut host, 5);
        assert!(host.events.world.mouse_polled);
        assert!(!host_taps(&mut host));
        // The game stops: the hold keeps the walk out for a while...
        game_reads_mouse(&mut host, false);
        run(&mut host, 3);
        assert!(!host.events.world.mouse_polled, "the flag follows the tick");
        run(&mut host, MOUSE_OWNERSHIP_TICKS as usize / 2);
        assert!(!host_taps(&mut host), "still held");
        // ...and then the host's tap walk is back.
        run(&mut host, MOUSE_OWNERSHIP_TICKS as usize);
        assert!(host_taps(&mut host));
    }

    #[test]
    fn a_game_that_reads_the_mouse_every_10th_tick_keeps_the_tap_walk_out() {
        let mut host = mouse_reading_game();
        for tick in 0..300 {
            game_reads_mouse(&mut host, tick % 10 == 0);
            host.step();
            if tick > 100 && tick % 25 == 0 {
                assert!(!host_taps(&mut host), "tick {tick}");
            }
        }
    }

    #[test]
    fn the_reset_history_tells_f12_from_the_title_command() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let history = |host: &EngineHost| {
            let scope = wolf_core::EventScope {
                map_id: 1,
                event_id: wolf_core::NO_MAP_EVENT,
            };
            host.events.world.variables.get_int(scope, 9_000_000 + 120)
        };
        assert_eq!(history(&host), 0, "nothing reset yet");
        host.soft_reset();
        assert_eq!(history(&host), 1, "F12");
        // The title command: command 174 in a started event.
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(
            scope,
            &[EventCommand {
                command_type: wolf_core::interpreter::OPCODE_RETURN_TO_TITLE,
                int_args: Vec::new(),
                branch_depth: 0,
                str_args: Vec::new(),
                route: None,
            }],
        );
        run(&mut host, 2);
        assert_eq!(history(&host), 2, "the title command");
        host.soft_reset();
        assert_eq!(history(&host), 1, "F12 again");
    }

    #[test]
    fn a_new_game_after_the_title_return_starts_without_a_hold() {
        let mut host = mouse_reading_game();
        game_reads_mouse(&mut host, true);
        run(&mut host, 5);
        host.return_to_title();
        game_reads_mouse(&mut host, false);
        run(&mut host, 3);
        assert!(host_taps(&mut host));
    }

    #[test]
    fn a_tap_anywhere_releases_a_hold() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let message = EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new("Wait\\!for it")],
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[message]);
        host.tap_assist = true;
        for _ in 0..60 {
            host.step();
        }
        let held = |host: &EngineHost| {
            host.events
                .shown_message()
                .is_some_and(wolf_core::message::ShownMessage::awaits_confirm)
        };
        assert!(held(&host));
        assert!(host.assist_tap(Tap::One(far_from_the_message(&host))));
        host.step();
        assert!(!held(&host), "released");
    }

    #[test]
    fn a_tap_on_a_message_starts_no_walk_and_the_hero_stays() {
        let mut host = assisted_message();
        let start = (host.player.tile_x, host.player.tile_y);
        // What the front end does with a tap: the mouse press and the assist.
        host.input.mouse = wolf_core::input::MouseState {
            x: 0,
            y: 0,
            left: true,
            ..wolf_core::input::MouseState::default()
        };
        assert!(host.assist_tap(Tap::One((0, 0))));
        host.step();
        host.input.mouse.left = false;
        assert_eq!(host.events.shown_message(), None, "the tap closed it");
        assert!(!host.is_tap_walking(), "no walk from a Confirm tap");
        assert!(!host.events.hero.has_forced_route());
        assert_eq!(host.tap_ring, None);
        for _ in 0..30 {
            host.step();
        }
        assert_eq!((host.player.tile_x, host.player.tile_y), start);
    }

    #[test]
    fn a_two_finger_tap_is_one_cancel_press() {
        let mut host = assisted_choices(0x32);
        assert!(host.assist_tap(Tap::Two));
        host.step();
        assert_eq!(host.events.interpreter.choices(), None, "the cancel case");
        // One press: the next tick has none.
        let mut host = assisted_message();
        assert!(host.assist_tap(Tap::Two));
        host.step();
        assert_eq!(host.events.shown_message(), None);
    }

    #[test]
    fn a_tap_is_nothing_while_variable_73_lets_the_windows_read_the_mouse() {
        let mut host = assisted_choices(0x32);
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
        assert!(!host.assist_tap(Tap::One(row_center(&host, 1))));
        assert!(!host.assist_tap(Tap::Two));
        host.step();
        assert_eq!(cursor(&host), Some(0));
        let mut host = assisted_message();
        host.events
            .world
            .variables
            .system
            .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
        assert!(!host.assist_tap(Tap::One(middle_of_the_message(&host))));
        host.step();
        assert!(host.events.shown_message().is_some());
    }

    #[test]
    fn a_tap_is_nothing_with_the_assist_off() {
        let mut host = assisted_choices(0x32);
        host.tap_assist = false;
        assert!(!host.assist_tap(Tap::One(row_center(&host, 1))));
        assert!(!host.assist_tap(Tap::Two));
        host.step();
        assert_eq!(cursor(&host), Some(0));
        let mut host = assisted_message();
        host.tap_assist = false;
        assert!(!host.assist_tap(Tap::One(middle_of_the_message(&host))));
        host.step();
        assert!(host.events.shown_message().is_some());
    }

    #[test]
    fn a_tap_on_the_message_above_choices_only_releases_a_hold() {
        // "\!" holds the text; the choices wait for it.
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let message = EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new("Pick\\!one of the two below, please")],
            route: None,
        };
        let choices = EventCommand {
            command_type: 102,
            int_args: vec![0x12],
            branch_depth: 0,
            str_args: vec![WolfString::new("One"), WolfString::new("Two")],
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[message, choices]);
        host.tap_assist = true;
        for _ in 0..60 {
            host.step();
        }
        let holding = |host: &EngineHost| {
            host.events
                .shown_message()
                .is_some_and(wolf_core::message::ShownMessage::awaits_confirm)
        };
        assert!(holding(&host));
        // A row is not tappable while the message holds the window.
        assert!(host.assist_tap(Tap::One(middle_of_the_message(&host))));
        host.step();
        assert!(!holding(&host), "released");
        assert!(host.events.interpreter.choices().is_some(), "not answered");
    }

    #[test]
    fn a_drag_does_nothing_while_a_hold_is_above_the_choices() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let message = EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new("Pick\\!one of the three below, please")],
            route: None,
        };
        let choices = EventCommand {
            command_type: 102,
            int_args: vec![0x33],
            branch_depth: 0,
            str_args: vec![
                WolfString::new("One"),
                WolfString::new("Two"),
                WolfString::new("Three"),
            ],
            route: None,
        };
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        host.events.interpreter.start(scope, &[message, choices]);
        host.tap_assist = true;
        for _ in 0..60 {
            host.step();
        }
        assert!(host.message_awaits_confirm());
        assert!(host.events.interpreter.choices().is_some());
        host.take_haptics();
        let from = row_center(&host, 0);
        let mut finger = Finger::at(&mut host, from);
        let to = row_center(&host, 2);
        finger.drag_to(&mut host, to, 2);
        let below = off_the_rows(&host, true, 60);
        finger.drag_to(&mut host, below, 2);
        assert_eq!(cursor(&host), Some(0));
        assert_eq!(host.take_haptics(), 0);
        finger.lift(&mut host);
        assert!(
            host.message_awaits_confirm(),
            "a drag does not release the hold"
        );
        assert_eq!(cursor(&host), Some(0));
    }

    #[test]
    fn a_drag_with_a_message_and_no_choice_window_is_dropped() {
        let mut host = assisted_message();
        host.take_haptics();
        let mut finger = Finger::at(&mut host, (100, 100));
        finger.drag_to(&mut host, (100, 300), 2);
        finger.lift(&mut host);
        assert_eq!(host.take_haptics(), 0);
        assert!(
            host.events.shown_message().is_some(),
            "a drag is no tap: the message stays"
        );
    }

    // ---- touch navigation of script screens --------------------------------

    /// Command 123 on the basic keys, waiting for a direction, confirm or
    /// cancel, into variable `n` of the map's scope.
    fn key_wait(n: i32) -> EventCommand {
        EventCommand {
            command_type: 123,
            int_args: vec![2_000_000 + n, 0xB1],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    fn pressed(host: &EngineHost, n: i32) -> i32 {
        host.events.world.variables.get_int(
            wolf_core::EventScope {
                map_id: 1,
                event_id: wolf_core::NO_MAP_EVENT,
            },
            2_000_000 + n,
        )
    }

    /// A script screen: eight key waits, each into its own variable, with
    /// touch navigation on and one tick run so the first wait is up.
    fn script_screen() -> EngineHost {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        let waits: Vec<_> = (0..8).map(key_wait).collect();
        host.events.interpreter.start(scope, &waits);
        host.touch_navigation = true;
        host.step();
        assert!(host.script_ui_active());
        host
    }

    fn run(host: &mut EngineHost, ticks: usize) {
        for _ in 0..ticks {
            host.step();
        }
    }

    /// A list of fourteen rows whose cursor stops at the ends, with a tap-select to row 9 made
    /// with `ticks` ticks allowed to a call of `step`: the calls it took and the bar's place.
    fn tap_select_row_nine(ticks: u32) -> (u32, (i32, i32)) {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.touch_navigation = true;
        host.tap_assist = true;
        host.probe_taps = true;
        host.replay_ticks_per_step = ticks;
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: wolf_core::NO_MAP_EVENT,
        };
        let screen = crate::probe::tests::Screen::new(14);
        host.events.interpreter.start(scope, &screen.commands());
        run(&mut host, 8);
        assert!(host.script_ui_active());
        let row = (40, 11 + 12 * 9);
        assert!(host.assist_tap(Tap::One(row)));
        assert!(host.is_probe_replaying(), "nine presses to make");
        let mut calls = 0;
        while host.is_probe_replaying() {
            host.step();
            calls += 1;
            assert!(calls < 1000);
        }
        run(&mut host, 20);
        let bar = host
            .events
            .world
            .pictures
            .get(10)
            .expect("the bar")
            .target();
        assert_eq!(host.take_haptics(), 1, "one tick for the whole path");
        (calls, (bar.x, bar.y))
    }

    #[test]
    fn a_tap_select_nine_rows_down_takes_a_few_calls_and_lands_on_the_row() {
        let (walked, bar) = tap_select_row_nine(1);
        assert_eq!(bar, (40, 11 + 12 * 9));
        let (calls, bar) = tap_select_row_nine(REPLAY_TICKS_PER_STEP);
        assert_eq!(bar, (40, 11 + 12 * 9), "the cursor is on the row");
        // Nine presses are more than one batch and far fewer than one call a tick.
        assert_eq!(calls, walked.div_ceil(REPLAY_TICKS_PER_STEP));
        assert!((2..=4).contains(&calls), "{calls} calls for {walked} ticks");
    }

    #[test]
    fn swipes_on_a_script_screen_press_their_directions_in_order() {
        let mut host = script_screen();
        assert!(host.assist_swipes(&[Swipe::Down, Swipe::Down, Swipe::Right, Swipe::Up]));
        run(&mut host, 12);
        // Numpad codes: 2 down, 6 right, 8 up. The same direction twice is
        // two presses.
        assert_eq!(
            (0..5).map(|n| pressed(&host, n)).collect::<Vec<_>>(),
            [2, 2, 6, 8, 0]
        );
    }

    #[test]
    fn a_tap_on_a_script_screen_is_one_confirm_and_two_fingers_are_cancel() {
        let mut host = script_screen();
        assert!(host.assist_tap(Tap::One((100, 100))));
        run(&mut host, 3);
        assert!(host.assist_tap(Tap::Two));
        run(&mut host, 3);
        assert_eq!(
            (pressed(&host, 0), pressed(&host, 1), pressed(&host, 2)),
            (10, 11, 0)
        );
    }

    #[test]
    fn a_tap_on_a_script_screen_starts_no_tap_walk() {
        let mut host = script_screen();
        host.tap_assist = true;
        host.input.mouse = wolf_core::MouseState {
            x: 120,
            y: 90,
            left: true,
            ..wolf_core::MouseState::default()
        };
        assert!(host.assist_tap(Tap::One((120, 90))));
        run(&mut host, 3);
        assert!(!host.is_tap_walking());
        assert_eq!(pressed(&host, 0), 10);
    }

    #[test]
    fn navigation_does_nothing_with_the_option_off() {
        let mut host = script_screen();
        host.touch_navigation = false;
        host.tap_assist = true;
        assert!(!host.script_ui_active());
        assert!(!host.assist_swipes(&[Swipe::Down]));
        assert!(!host.assist_tap(Tap::One((100, 100))));
        // The two-finger Cancel belongs to the tap assist (P3), not to this
        // option.
        host.tap_assist = false;
        assert!(!host.assist_tap(Tap::Two));
        run(&mut host, 6);
        assert_eq!(pressed(&host, 0), 0, "nothing answered the wait");
    }

    #[test]
    fn navigation_does_nothing_outside_a_script_screen() {
        // The map: no main event, only a parallel event polling the keys.
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.touch_navigation = true;
        host.tap_assist = true;
        host.events.world.basic_key_reads.parallel = Some(wolf_core::BasicKeyRead::Polled);
        assert!(!host.script_ui_active());
        assert!(!host.assist_swipes(&[Swipe::Down]));
        assert!(!host.assist_tap(Tap::One((100, 100))));
        host.tap_assist = false;
        assert!(!host.assist_tap(Tap::Two));
        assert_eq!(host.assist_pulse, (false, false));
        assert!(host.swipe_queue.is_empty());
    }

    #[test]
    fn a_message_or_choice_window_is_not_a_script_screen() {
        // The rules of the windows own the tap, whatever was read last.
        let mut host = assisted_message();
        host.touch_navigation = true;
        host.events.world.basic_key_reads.main = Some(wolf_core::BasicKeyRead::Waiting);
        assert!(!host.script_ui_active());
        assert!(!host.assist_swipes(&[Swipe::Down]));
        let mut host = assisted_choices(0x32);
        host.touch_navigation = true;
        host.events.world.basic_key_reads.main = Some(wolf_core::BasicKeyRead::Waiting);
        assert!(!host.script_ui_active());
        assert!(!host.assist_swipes(&[Swipe::Down]));
    }

    #[test]
    fn swipes_not_pressed_when_the_screen_ends_are_dropped() {
        // A press that arrived on the map would walk the hero.
        let mut host = script_screen();
        assert!(host.assist_swipes(&[Swipe::Left, Swipe::Left, Swipe::Left]));
        // The event ends at once: the first wait is answered, the rest are
        // taken away.
        host.events.interpreter = wolf_core::EventInterpreter::new();
        run(&mut host, 2);
        assert!(host.swipe_queue.is_empty());
        assert!(!host.swipe_gap);
    }

    #[test]
    fn windows_start_their_text_at_system_variable_8() {
        // `Game.dat`'s base font size (20) is not what windows use: they
        // read system variable 8, 12 on the default 320 x 240 screen, as
        // events set it.
        let mut game = AssetLoader::load_from(None);
        game.fonts.base_size = 20;
        let mut host = EngineHost::new(game);
        assert_eq!(host.fonts.borrow().base_size(), 20);
        host.render_windows();
        assert_eq!(host.fonts.borrow().base_size(), 12);
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_BASE_FONT_SIZE, 22);
        host.render_windows();
        assert_eq!(host.fonts.borrow().base_size(), 22);
    }

    #[test]
    fn set_font_replaces_a_slot_and_warns_about_bad_bytes() {
        use wolf_render::test_font::synthetic_font;
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        host.set_font(2, &synthetic_font("Injected"));
        assert_eq!(host.fonts.borrow().font_name(2), Some("Injected"));
        host.set_font(7, &synthetic_font("Injected"));
        host.set_font(0, b"junk");
        let warnings = warnings.borrow();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].starts_with("font slot 7 not loaded"),
            "{warnings:?}"
        );
        assert!(
            warnings[1].starts_with("font slot 0 not loaded"),
            "{warnings:?}"
        );
    }

    #[test]
    fn the_scene_is_upscaled_and_the_ui_drawn_at_presentation_size() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.text_entry = Some(TextEntry::new(&TextInputRequest {
            max_chars: 8,
            initial: None,
            cancellable: true,
        }));
        host.render();
        assert_eq!(
            host.presentation(),
            &host.framebuffer,
            "no upscale by default"
        );

        host.use_high_res_ui();
        host.render();
        let (scene, shown) = (&host.framebuffer, host.presentation());
        assert_eq!((scene.width, scene.height), (320, 240));
        assert_eq!((shown.width, shown.height), (640, 480));
        // The scene is enlarged 2x, nearest neighbor, above the windows.
        for (x, y) in [(0, 0), (160, 100), (319, 3)] {
            let pixel = scene.get_pixel(x, y);
            assert_eq!(shown.get_pixel(2 * x, 2 * y), pixel);
            assert_eq!(shown.get_pixel(2 * x + 1, 2 * y + 1), pixel);
        }
        // The input box is at presentation resolution: the outer frame is
        // 8 pixels in from the edges, and the scene itself has none.
        let height = 2 * 18 + 2 * 12;
        let top = 480 - 8 - height;
        assert_eq!(
            shown.get_pixel(8, top),
            Some(wolf_render::dialog::WINDOW_OUTER)
        );
        assert_eq!(
            shown.get_pixel(631, top),
            Some(wolf_render::dialog::WINDOW_OUTER)
        );
        assert_ne!(
            scene.get_pixel(4, 194),
            Some(wolf_render::dialog::WINDOW_OUTER)
        );
    }

    /// Shows a 4 x 4 white square picture at (5, 5).
    fn show_square(host: &mut EngineHost) {
        show_square_as(host, 1);
    }

    /// [`show_square`] as picture `id`.
    fn show_square_as(host: &mut EngineHost, id: i32) {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::Window {
                    file: "<SQUARE>".to_owned(),
                    width: 4,
                    height: 4,
                },
                change: PictureChange {
                    x: Some(5),
                    y: Some(5),
                    ..PictureChange::default()
                },
            },
        });
    }

    #[test]
    fn pictures_are_drawn_on_the_presentation_at_its_scale() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.use_high_res_ui();
        show_square(&mut host);
        host.render();
        let white = Some(Color::WHITE);
        let shown = host.presentation();
        assert_eq!((shown.width, shown.height), (640, 480));
        // 10..18 on the 2x surface, not the 5..9 enlarged afterwards from a
        // scene that held them.
        assert_eq!(shown.get_pixel(10, 10), white);
        assert_eq!(shown.get_pixel(17, 17), white);
        assert_ne!(shown.get_pixel(18, 10), white);
        assert_ne!(host.framebuffer.get_pixel(6, 6), white, "not in the scene");

        let mut plain = EngineHost::new(AssetLoader::load_from(None));
        show_square(&mut plain);
        plain.render();
        assert_eq!(plain.presentation().get_pixel(5, 5), white);
        assert_ne!(plain.presentation().get_pixel(9, 5), white);
    }

    /// A full-screen white picture `id`.
    fn show_screen_picture(host: &mut EngineHost, id: i32) {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::Window {
                    file: "<SQUARE>".to_owned(),
                    width: 320,
                    height: 240,
                },
                change: PictureChange {
                    x: Some(0),
                    y: Some(0),
                    ..PictureChange::default()
                },
            },
        });
    }

    /// Whether any pixel of the frame shown is not the white picture's.
    fn shows_scene_through(host: &EngineHost) -> bool {
        let shown = host.presentation();
        (0..shown.height)
            .any(|y| (0..shown.width).any(|x| shown.get_pixel(x, y) != Some(Color::WHITE)))
    }

    #[test]
    fn the_legacy_order_draws_negative_pictures_under_the_hero() {
        // An opaque -1 picture over the whole screen: the hero, drawn after
        // it, shows; one behind the ground is covered by the
        // opaque tiles. The default order covers it all, and so does a
        // picture at 0 or 100000 in either order.
        for (order, id, hero_shows) in [
            (PictureOrder::Legacy, -1, true),
            (PictureOrder::Legacy, -100_000, true),
            (PictureOrder::AfterScene, -1, false),
            (PictureOrder::Legacy, 0, false),
            (PictureOrder::Legacy, 100_000, false),
            // The pictures from 100,000 are drawn after the windows in the
            // Ver 2 order as well: the loading screen (799901) and the
            // battle scenes of the Basic System are made of them.
            (PictureOrder::AfterScene, 0, false),
            (PictureOrder::AfterScene, 100_000, false),
            (PictureOrder::AfterScene, 799_901, false),
        ] {
            let mut host = EngineHost::new(AssetLoader::load_from(None));
            host.picture_order = order;
            show_screen_picture(&mut host, id);
            host.render();
            assert_eq!(
                shows_scene_through(&host),
                hero_shows,
                "{order:?} picture {id}"
            );
        }
    }

    #[test]
    fn a_game_takes_the_picture_order_of_its_target() {
        let mut loaded = AssetLoader::load_from(None);
        assert_eq!(
            EngineHost::new(loaded.clone()).picture_order,
            PictureOrder::AfterScene
        );
        let mut mad_father = loaded.clone();
        mad_father.title = "a v2.x Wolf game".to_owned();
        assert!(!mad_father.system_info.legacy_windows);
        assert_eq!(
            EngineHost::new(mad_father).picture_order,
            PictureOrder::Legacy
        );
        loaded.system_info = loaded.system_info.with_legacy_windows(true);
        assert_eq!(EngineHost::new(loaded).picture_order, PictureOrder::Legacy);
    }

    #[test]
    fn the_map_zoom_does_not_scale_pictures() {
        // 200 % around (0, 0): the 4 x 4 square at (5, 5) keeps its rect,
        // drawn after the scene or inside it.
        for (order, id) in [
            (PictureOrder::AfterScene, 1),
            (PictureOrder::Legacy, 1),
            (PictureOrder::Legacy, -1),
        ] {
            let mut host = EngineHost::new(AssetLoader::load_from(None));
            host.picture_order = order;
            host.events.world.map_zoom.change(0, 0, 200, 0);
            assert_eq!(host.events.world.map_zoom.percent(), 200);
            show_square_as(&mut host, id);
            host.render();
            let white = Some(Color::WHITE);
            let shown = host.presentation();
            assert_eq!(shown.get_pixel(5, 5), white, "{order:?} {id}");
            assert_eq!(shown.get_pixel(8, 8), white, "{order:?} {id}");
            assert_ne!(shown.get_pixel(9, 5), white, "{order:?} {id}: not enlarged");
            assert_ne!(shown.get_pixel(5, 9), white, "{order:?} {id}: not enlarged");
        }
    }

    #[test]
    fn the_frozen_screen_keeps_the_pictures_at_presentation_size() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.use_high_res_ui();
        show_square(&mut host);
        host.render();
        host.events.world.screen_transition.frozen = true;
        host.capture_frozen_frame();
        host.events.world.pictures = Default::default();
        host.render();
        let shown = host.presentation();
        assert_eq!((shown.width, shown.height), (640, 480));
        assert_eq!(shown.get_pixel(10, 10), Some(Color::WHITE));
    }

    #[test]
    fn the_text_shadow_variable_darkens_the_text() {
        use wolf_render::test_font::synthetic_font;
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.set_font(0, &synthetic_font("Shadowed"));
        host.render();
        assert!(!host.fonts.borrow().text_shadow());
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_TEXT_SHADOW, 1);
        host.render();
        assert!(host.fonts.borrow().text_shadow());
    }

    fn paint_diagnostic(host: &EngineHost, width: u32, height: u32) -> Vec<Color> {
        let mut pixels = vec![Color::TRANSPARENT; width as usize * height as usize];
        host.render_diagnostic_overlay(&mut OverlayCanvas::from_slice(width, height, &mut pixels));
        pixels
    }

    #[test]
    fn the_panel_draws_at_window_resolution_and_leaves_the_game_frame_alone() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.render();
        let plain = host.framebuffer.clone();
        let plain_presentation = host.presentation().clone();
        let blank = vec![Color::TRANSPARENT; 640 * 480];
        assert_eq!(paint_diagnostic(&host, 640, 480), blank, "closed: nothing");

        host.hud.toggle(wolf_render::HudTab::Engine);
        host.render();
        assert_eq!(host.framebuffer, plain, "the game frame stays pristine");
        assert_eq!(*host.presentation(), plain_presentation);
        assert_ne!(
            paint_diagnostic(&host, 640, 480),
            blank,
            "the overlay is drawn"
        );

        host.hud.close();
        assert_eq!(
            paint_diagnostic(&host, 640, 480),
            blank,
            "closing leaves no trace"
        );
    }

    #[test]
    fn the_scroll_extent_follows_the_open_tab() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        assert_eq!(host.hud_scroll_extent(), 0, "closed");
        host.hud.toggle(wolf_render::HudTab::Engine);
        assert!(host.hud_scroll_extent() > 0);
        host.hud.toggle(wolf_render::HudTab::Pictures);
        assert_eq!(host.hud_scroll_extent(), 0, "no pictures to list");
    }

    #[test]
    fn the_audio_tab_shows_the_levels_the_front_end_set() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.hud.toggle(wolf_render::HudTab::Audio);
        let without = paint_diagnostic(&host, 800, 600);
        host.set_audio_levels(
            Some(AudioLevels {
                master: 80,
                bgm: 70,
                se: 60,
            }),
            Some("Built-in".to_owned()),
        );
        assert_ne!(paint_diagnostic(&host, 800, 600), without);
    }

    #[test]
    fn the_frame_rate_is_read_over_half_a_second_of_ticks() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let ms = Duration::from_millis;
        host.record_ticks(ms(0), 1, ms(2));
        host.record_ticks(ms(250), 15, ms(30));
        assert_eq!(host.perf.fps, 0.0, "not yet a whole window");
        host.record_ticks(ms(500), 15, ms(30));
        assert_eq!(host.perf.fps, 62.0, "31 ticks in 0.5 s");
        assert_eq!(host.perf.tick_us, 2000);
        host.record_draw(ms(3));
        assert_eq!(host.perf.draw_us, 3000);
    }

    #[test]
    fn the_overlay_shows_the_pacing_a_front_end_measured() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.hud.toggle(wolf_render::HudTab::Engine);
        let without = paint_diagnostic(&host, 800, 600);
        host.set_pacing(Some(wolf_render::PacingHud {
            present_p95_us: 16_900,
            late_1ms: 4,
            late_4ms: 1,
            double_ticks: 2,
        }));
        assert_ne!(
            paint_diagnostic(&host, 800, 600),
            without,
            "the pacing line is drawn"
        );
        assert!(host.perf.pacing.is_some());
        host.set_pacing(None);
        // Not compared to `without` pixel for pixel: the overlay's memory line shows the live
        // resident size of the process, which moves between two renders.
        assert!(host.perf.pacing.is_none(), "and goes with the measurement");
    }

    fn sheet_png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::new(width, height)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    /// A host on a streamed game whose archive holds `paths` (of the `Data`
    /// folder), none fetched yet, with the warnings it gives.
    fn host_waiting_for(
        paths: &[&str],
    ) -> (
        EngineHost,
        Rc<crate::streaming::StreamingVfs>,
        Rc<RefCell<Vec<String>>>,
    ) {
        use crate::sideload::{read_zip_directory, test_support::zip};
        let mut names = vec!["Data/BasicData/Game.dat".to_owned()];
        names.extend(paths.iter().map(|path| format!("Data/{path}")));
        let entries: Vec<(&[u8], &[u8], bool)> = names
            .iter()
            .map(|name| (name.as_bytes(), b"x".as_slice(), false))
            .collect();
        let archive = zip(&entries);
        let index = crate::streaming::StreamingIndex::new(
            read_zip_directory(&archive).unwrap(),
            archive.len() as u64,
        );
        let vfs = Rc::new(crate::streaming::StreamingVfs::new(Some(index)));
        let mut game = AssetLoader::load_from(None);
        game.files = Some(vfs.clone());
        let mut host = EngineHost::new(game);
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        (host, vfs, warnings)
    }

    fn size(texture: &Option<Texture>) -> Option<(u32, u32)> {
        texture
            .as_ref()
            .map(|texture| (texture.width, texture.height))
    }

    #[test]
    fn a_leader_sheet_still_downloading_is_waited_for() {
        let (mut host, vfs, warnings) = host_waiting_for(&["CharaChip/Late.png"]);
        host.events.world.party.insert(1, "CharaChip/Late.png");
        host.step();
        host.step();
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
        // Asking for it is what gets it fetched.
        assert_eq!(vfs.take_demanded(), ["CharaChip/Late.png"]);
        vfs.insert("CharaChip/Late.png", sheet_png(96, 128));
        host.step();
        assert_eq!(size(&host.player_texture), Some((96, 128)));
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
    }

    #[test]
    fn a_leader_sheet_the_archive_lacks_is_reported_once() {
        let (mut host, _vfs, warnings) = host_waiting_for(&[]);
        host.events.world.party.insert(1, "CharaChip/Nope.png");
        host.step();
        host.step();
        assert_eq!(
            *warnings.borrow(),
            ["leader sprite \"CharaChip/Nope.png\" not found"]
        );
    }

    #[test]
    fn a_follower_sheet_still_downloading_is_waited_for() {
        let (mut host, vfs, warnings) = host_waiting_for(&["CharaChip/Friend.png"]);
        host.events.world.party.insert(2, "CharaChip/Friend.png");
        host.step();
        host.step();
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
        assert!(host.follower_textures[0].is_none());
        vfs.insert("CharaChip/Friend.png", sheet_png(48, 64));
        host.step();
        assert_eq!(size(&host.follower_textures[0]), Some((48, 64)));
    }

    /// A `side` x `side` PNG of one `color`.
    fn flat_png(side: u32, color: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(side, side, image::Rgba(color))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    fn show_picture(host: &mut EngineHost, id: i32, file: &str) {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::File(file.to_owned()),
                change: PictureChange::default(),
            },
        });
    }

    fn erase_picture(host: &mut EngineHost, id: i32) {
        use wolf_core::picture::{PictureAction, PictureCommand};
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Erase { duration: 0 },
        });
    }

    /// A host whose game folder holds the 32 x 32 pictures `Picture/A.png`, `B.png` and `C.png`
    /// (4096 bytes decoded each), each of its own color.
    fn host_with_pictures() -> EngineHost {
        let mut memory = crate::files::MemoryFiles::new();
        for (name, color) in [
            ("A", [255, 0, 0, 255]),
            ("B", [0, 255, 0, 255]),
            ("C", [0, 0, 255, 255]),
        ] {
            memory.insert(&format!("Picture/{name}.png"), flat_png(32, color));
        }
        let mut game = AssetLoader::load_from(None);
        game.files = Some(crate::files::open_memory_files(memory));
        EngineHost::new(game)
    }

    #[test]
    fn a_video_picture_is_a_blank_stand_in_not_a_missing_file() {
        // Some games show movies as pictures; the engine plays none, and the file is not an image to decode.
        let mut host = host_with_pictures();
        for (id, file) in ["Movie/a.ogv", "Movie/b.MP4", "Movie/c.avi", "Movie/d.wmv"]
            .into_iter()
            .enumerate()
        {
            show_picture(&mut host, i32::try_from(id).unwrap() + 1, file);
        }
        host.step();
        assert_eq!(host.faults(), []);
        assert!(host.missing_pictures().is_empty());
        let stand_in = &host.picture_textures["Movie/a.ogv"];
        assert_eq!((stand_in.width, stand_in.height), (1, 1));
        assert!(host.picture_textures.contains_key("Movie/b.MP4"));
    }

    #[test]
    fn a_picture_that_is_not_a_video_and_not_there_is_still_a_fault() {
        let mut host = host_with_pictures();
        show_picture(&mut host, 1, "Picture/Nope.png");
        host.step();
        assert_eq!(host.faults().len(), 1);
        assert_eq!(host.faults()[0].category, FaultCategory::MissingPicture);
    }

    #[test]
    fn a_map_without_size_takes_a_transfer_to_its_origin() {
        // An event-only controller map has a size of 0 x 0 and only tile (0, 0) to stand on.
        let mut host = quiet_host();
        host.map.width = 0;
        host.map.height = 0;
        let map_id = host.events.map_id;
        assert_eq!(host.transfer(map_id, 0, 0), Ok(()));
        assert!(matches!(
            host.transfer(map_id, 1, 0),
            Err(TransferError::OutOfBounds { .. })
        ));
        assert!(matches!(
            host.transfer(map_id, 0, -1),
            Err(TransferError::OutOfBounds { .. })
        ));
    }

    #[test]
    fn only_a_missing_sprite_or_image_is_a_warning_not_a_fault_of_the_engine() {
        assert!(FaultCategory::MissingSprite.is_warning());
        assert!(FaultCategory::MissingImage.is_warning());
        for category in [
            FaultCategory::MissingPicture,
            FaultCategory::MissingAudio,
            FaultCategory::SkippedOpcode,
            FaultCategory::ScriptError,
            FaultCategory::Hang,
        ] {
            assert!(!category.is_warning(), "{category}");
        }
    }

    /// Shows picture `id` of `file` at `opacity`.
    fn show_picture_at(host: &mut EngineHost, id: i32, file: &str, opacity: i32) {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::File(file.to_owned()),
                change: PictureChange {
                    opacity: Some(opacity),
                    ..PictureChange::default()
                },
            },
        });
    }

    #[test]
    fn an_invisible_picture_is_not_decoded_until_it_shows() {
        let mut host = host_with_pictures();
        show_picture_at(&mut host, 1, "Picture/A.png", 0);
        host.step();
        assert!(
            host.picture_textures.is_empty(),
            "opacity 0 decodes nothing"
        );
        assert!(host.missing_pictures().is_empty());
        // An opacity change that fades it in decodes it for the fade.
        {
            use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
            host.events.world.pictures.apply(PictureCommand {
                ids: (1, 1),
                delay: 0,
                action: PictureAction::Move(PictureChange {
                    opacity: Some(255),
                    duration: 30,
                    ..PictureChange::default()
                }),
            });
        }
        host.step();
        assert!(host.picture_textures.contains_key("Picture/A.png"));
    }

    #[test]
    fn a_missing_file_behind_an_invisible_picture_is_no_fault() {
        let mut host = host_with_pictures();
        show_picture_at(&mut host, 1, "Picture/Nope.png", 0);
        host.step();
        assert!(host.missing_pictures().is_empty());
        assert_eq!(host.faults(), []);
    }

    #[test]
    fn screenshot_pictures_bind_the_framebuffer_without_a_file() {
        let mut host = host_with_pictures();
        host.framebuffer.pixels.fill(Color::rgb(10, 20, 30));
        show_picture(&mut host, 1, "<SCREENSHOT>");
        show_picture(&mut host, 2, "<MAP_SCREENSHOT>");
        host.step();
        assert!(host.missing_pictures().is_empty());
        assert_eq!(host.faults(), []);
        for name in ["<SCREENSHOT>", "<MAP_SCREENSHOT>"] {
            let texture = &host.picture_textures[name];
            assert_eq!(
                (texture.width, texture.height),
                (host.framebuffer.width, host.framebuffer.height)
            );
        }
        // Once erased, the capture goes, and the next showing takes a new one.
        erase_picture(&mut host, 1);
        host.step();
        assert!(!host.picture_textures.contains_key("<SCREENSHOT>"));
        assert!(host.picture_textures.contains_key("<MAP_SCREENSHOT>"));
    }

    #[test]
    fn pictures_over_the_texture_budget_are_dropped_unless_shown() {
        let mut host = host_with_pictures();
        let mib = 1024 * 1024;
        let default = if cfg!(any(target_arch = "wasm32", target_os = "android")) {
            128 * mib
        } else {
            512 * mib
        };
        assert_eq!(host.texture_budget(), Some(default));
        host.set_texture_budget(Some(2 * 4096));
        assert_eq!(host.texture_budget(), Some(2 * 4096));
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        erase_picture(&mut host, 1);
        show_picture(&mut host, 2, "Picture/B.png");
        host.step();
        assert_eq!(host.picture_textures.len(), 2);
        // C makes three, over the budget: A, shown longest ago, goes.
        erase_picture(&mut host, 2);
        show_picture(&mut host, 3, "Picture/C.png");
        host.step();
        let mut kept: Vec<&str> = host.picture_textures.keys().map(String::as_str).collect();
        kept.sort_unstable();
        assert_eq!(kept, ["Picture/B.png", "Picture/C.png"]);
        assert_eq!(host.texture_evictions(), 1);
        // A picture on screen stays even when the budget cannot hold it.
        host.set_texture_budget(Some(1));
        host.step();
        let kept: Vec<&str> = host.picture_textures.keys().map(String::as_str).collect();
        assert_eq!(kept, ["Picture/C.png"]);
    }

    #[test]
    fn the_overlay_memory_figures_count_the_pictures_the_budget_and_the_glyphs() {
        const MIB: f32 = 1024.0 * 1024.0;
        let mut host = host_with_pictures();
        let none = host.hud_memory();
        assert_eq!(none.texture_used_mib, 0.0);
        let default_mib = if cfg!(any(target_arch = "wasm32", target_os = "android")) {
            128.0
        } else {
            512.0
        };
        assert_eq!(none.texture_budget_mib, Some(default_mib));
        assert_eq!(none.texture_evictions, 0);

        host.set_texture_budget(Some(2 * 4096));
        for (id, file) in [(1, "A"), (2, "B"), (3, "C")] {
            show_picture(&mut host, id, &format!("Picture/{file}.png"));
            host.step();
            erase_picture(&mut host, id);
        }
        let memory = host.hud_memory();
        assert_eq!(memory.texture_budget_mib, Some(2.0 * 4096.0 / MIB));
        assert_eq!(
            memory.texture_used_mib,
            2.0 * 4096.0 / MIB,
            "two of three kept"
        );
        assert_eq!(memory.texture_evictions, 1);
        assert_eq!(
            memory.glyph_cache_count,
            host.fonts.borrow().glyph_cache_count()
        );
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let (rss, hwm) = (memory.vm_rss_mib.unwrap(), memory.vm_hwm_mib.unwrap());
            assert!(rss > 0.0 && hwm >= rss, "{rss} {hwm}");
        }
    }

    #[test]
    fn a_dropped_picture_is_decoded_again_exactly_when_shown_again() {
        let mut host = host_with_pictures();
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        let first = host.picture_textures["Picture/A.png"].clone();
        host.set_texture_budget(Some(1));
        erase_picture(&mut host, 1);
        show_picture(&mut host, 2, "Picture/B.png");
        host.step();
        assert!(!host.picture_textures.contains_key("Picture/A.png"));
        assert!(host.missing_pictures().is_empty());
        erase_picture(&mut host, 2);
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        assert_eq!(host.picture_textures["Picture/A.png"], first);
        assert!(host.missing_pictures().is_empty());
    }

    #[test]
    fn the_texture_budget_does_not_change_the_frame() {
        let draw = |budget: Option<usize>| {
            let mut host = host_with_pictures();
            host.set_texture_budget(budget);
            let mut frames = Vec::new();
            for (tick, file) in ["A", "B", "A", "C", "B", "A"].into_iter().enumerate() {
                if tick > 0 {
                    erase_picture(&mut host, 1);
                }
                show_picture(&mut host, 1, &format!("Picture/{file}.png"));
                host.step();
                host.render();
                frames.push(host.framebuffer.clone());
            }
            (frames, host.texture_evictions())
        };
        let (unbounded, none) = draw(None);
        let (bounded, dropped) = draw(Some(1));
        assert_eq!(none, 0);
        assert!(dropped >= 4, "{dropped}");
        assert_eq!(bounded, unbounded);
    }

    fn kept_pictures(host: &EngineHost) -> Vec<&str> {
        let mut kept: Vec<&str> = host.picture_textures.keys().map(String::as_str).collect();
        kept.sort_unstable();
        kept
    }

    #[test]
    fn critical_pressure_drops_every_picture_off_the_scene() {
        let mut host = host_with_pictures();
        // No budget: nothing is ever dropped but by the operating system's call.
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        erase_picture(&mut host, 1);
        show_picture(&mut host, 2, "Picture/B.png");
        show_picture(&mut host, 3, "Picture/C.png");
        host.step();
        assert_eq!(
            kept_pictures(&host),
            ["Picture/A.png", "Picture/B.png", "Picture/C.png"]
        );
        for level in [MemoryPressureLevel::Critical, MemoryPressureLevel::Hidden] {
            let mut host = host_with_pictures();
            show_picture(&mut host, 1, "Picture/A.png");
            show_picture(&mut host, 2, "Picture/B.png");
            host.step();
            erase_picture(&mut host, 1);
            host.step();
            assert_eq!(host.trim_memory(level), 1, "{level:?}");
            assert_eq!(kept_pictures(&host), ["Picture/B.png"], "{level:?}");
            assert_eq!(host.texture_evictions(), 1);
            // Nothing more is off the scene.
            assert_eq!(host.trim_memory(level), 0, "{level:?}");
        }
    }

    #[test]
    fn moderate_pressure_drops_only_pictures_idle_for_ten_seconds() {
        let mut host = host_with_pictures();
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        erase_picture(&mut host, 1);
        show_picture(&mut host, 2, "Picture/B.png");
        for _ in 0..300 {
            host.step();
        }
        assert_eq!(host.trim_memory(MemoryPressureLevel::Moderate), 0);
        assert_eq!(kept_pictures(&host), ["Picture/A.png", "Picture/B.png"]);
        for _ in 0..400 {
            host.step();
        }
        // A was last on screen more than 600 ticks ago, B is on screen now.
        assert_eq!(host.trim_memory(MemoryPressureLevel::Moderate), 1);
        assert_eq!(kept_pictures(&host), ["Picture/B.png"]);
    }

    #[test]
    fn a_steady_scene_still_refreshes_the_recency_of_its_pictures() {
        let mut host = host_with_pictures();
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        let first = host.picture_budget.last_shown("Picture/A.png").unwrap();
        // Loaded already: the later frames take the early return, and the
        // picture is still noted as shown.
        for _ in 0..5 {
            host.step();
        }
        let later = host.picture_budget.last_shown("Picture/A.png").unwrap();
        assert!(later >= first + 5, "{first} -> {later}");
        assert!(host.missing_pictures().is_empty());
    }

    #[test]
    fn a_trimmed_picture_comes_back_and_the_frame_does_not_change() {
        let mut host = host_with_pictures();
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        host.render();
        let before = host.framebuffer.clone();
        let decoded = host.picture_textures["Picture/A.png"].clone();
        // The picture on screen is kept, and so is the frame.
        host.trim_memory(MemoryPressureLevel::Critical);
        host.render();
        assert_eq!(host.framebuffer, before);
        // Off the scene it goes, and when shown again it is decoded the same.
        erase_picture(&mut host, 1);
        host.step();
        host.trim_memory(MemoryPressureLevel::Hidden);
        assert!(host.picture_textures.is_empty());
        show_picture(&mut host, 1, "Picture/A.png");
        host.step();
        assert_eq!(host.picture_textures["Picture/A.png"], decoded);
        assert!(host.missing_pictures().is_empty());
        host.render();
        assert_eq!(host.framebuffer, before);
    }

    #[test]
    fn a_picture_still_downloading_is_not_given_up_on() {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
        let (mut host, vfs, warnings) = host_waiting_for(&["Picture/Late.png"]);
        host.events.world.pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::File("Picture/Late.png".to_owned()),
                change: PictureChange::default(),
            },
        });
        host.step();
        host.step();
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
        assert!(host.missing_pictures().is_empty());
        vfs.insert("Picture/Late.png", sheet_png(32, 32));
        host.step();
        assert!(host.picture_textures.contains_key("Picture/Late.png"));
    }

    #[test]
    fn a_picture_the_archive_lacks_is_given_up_on_with_a_warning() {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
        let (mut host, _vfs, warnings) = host_waiting_for(&[]);
        host.events.world.pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::File("Picture/Nope.png".to_owned()),
                change: PictureChange::default(),
            },
        });
        host.step();
        assert_eq!(
            *warnings.borrow(),
            ["picture \"Picture/Nope.png\" not found"]
        );
        assert!(host.missing_pictures().contains("Picture/Nope.png"));
    }

    #[test]
    fn an_icon_still_downloading_is_not_given_up_on() {
        let (mut host, vfs, warnings) = host_waiting_for(&["SystemFile/Late.png"]);
        let image = InlineImage::File("SystemFile/Late.png".to_owned());
        host.load_inline_images(vec![image.clone()]);
        host.load_inline_images(vec![image.clone()]);
        assert_eq!(*warnings.borrow(), Vec::<String>::new());
        vfs.insert("SystemFile/Late.png", sheet_png(16, 16));
        host.load_inline_images(vec![image.clone()]);
        assert!(host.inline_images.contains_key(&image));
    }

    #[test]
    fn an_event_sheet_still_downloading_is_loaded_when_it_arrives() {
        use wolf_parsers::WolfString;
        let (_, vfs, _) = host_waiting_for(&["CharaChip/Late.png"]);
        let mut host = host_with_a_parallel_event();
        host.files = Some(vfs.clone());
        host.map.events[0].pages[0].graphic_name = WolfString::new("CharaChip/Late.png");
        host.watch_event_sheets();
        host.step();
        assert!(!host.event_textures.contains_key("CharaChip/Late.png"));
        vfs.insert("CharaChip/Late.png", sheet_png(96, 128));
        host.step();
        assert!(host.event_textures.contains_key("CharaChip/Late.png"));
        // Once it is here nothing waits for it.
        assert!(host.waiting_sheets.is_empty());
    }

    #[test]
    fn a_loaded_game_whose_map_is_still_downloading_waits_for_it() {
        let (mut host, vfs, blank) = streamed_host();
        host.transfer_waiting(
            7,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                events: Vec::new(),
                tiles: None,
                direction: 4,
                hero_opacity: None,
            },
        );
        assert_eq!(
            host.pending_transfer(),
            Some(PendingTransfer {
                target_map_id: 7,
                at: HalfPoint::of_tile(3, 4)
            })
        );
        // Nothing moved or turned yet, and the game holds still.
        let facing = host.player.facing;
        host.step();
        assert_ne!(host.events.map_id, 7);
        assert_eq!(host.player.facing, facing);
        vfs.insert("MapData/Map007.mps", blank);
        assert_eq!(host.resume_pending_transfer(), Ok(true));
        assert_eq!(host.events.map_id, 7);
        assert_eq!(host.player.facing, Direction::Left);
        assert_eq!(host.pending_transfer(), None);
    }

    #[test]
    fn a_loaded_game_given_up_on_still_faces_where_it_was_saved() {
        let (mut host, _vfs, _blank) = streamed_host();
        host.transfer_waiting(
            7,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                events: Vec::new(),
                tiles: None,
                direction: 6,
                hero_opacity: None,
            },
        );
        host.cancel_pending_transfer();
        assert_eq!(host.pending_transfer(), None);
        assert_eq!(host.player.facing, Direction::Right);
    }

    #[test]
    fn a_loaded_game_gives_the_hero_the_opacity_it_was_saved_with() {
        let (mut host, vfs, blank) = streamed_host();
        vfs.insert("MapData/Map007.mps", blank);
        // The game over faded her out; the save held her opaque.
        host.events.hero.opacity = 0;
        host.transfer_waiting(
            7,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                events: Vec::new(),
                tiles: None,
                direction: 2,
                hero_opacity: Some(u8::MAX),
            },
        );
        assert_eq!(host.events.hero.opacity, u8::MAX);
        // A save made while she was half faded gives that back, and an engine save (no
        // opacity) leaves her as she is.
        for (saved, shown, want) in [(Some(40), 0, 40), (None, 90, 90)] {
            host.events.hero.opacity = shown;
            host.transfer_waiting(
                7,
                HalfPoint::of_tile(3, 4),
                FollowUp::LoadedGame {
                    events: Vec::new(),
                    tiles: None,
                    direction: 2,
                    hero_opacity: saved,
                },
            );
            assert_eq!(host.events.hero.opacity, want, "saved {saved:?}");
        }
    }

    #[test]
    fn a_loaded_game_waiting_for_its_map_gives_the_hero_her_opacity_when_it_arrives() {
        let (mut host, vfs, blank) = streamed_host();
        host.events.hero.opacity = 0;
        host.transfer_waiting(
            7,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                events: Vec::new(),
                tiles: None,
                direction: 2,
                hero_opacity: Some(u8::MAX),
            },
        );
        assert_eq!(host.events.hero.opacity, 0, "not before the map is there");
        vfs.insert("MapData/Map007.mps", blank);
        assert_eq!(host.resume_pending_transfer(), Ok(true));
        assert_eq!(host.events.hero.opacity, u8::MAX);
    }

    #[test]
    fn a_loaded_game_whose_map_the_archive_lacks_is_skipped_at_once() {
        let (mut host, _vfs, _blank) = streamed_host();
        let warnings = Rc::new(RefCell::new(Vec::new()));
        let sink = warnings.clone();
        host.set_warning_sink(Box::new(move |message| {
            sink.borrow_mut().push(message.to_owned());
        }));
        host.transfer_waiting(
            40,
            HalfPoint::of_tile(3, 4),
            FollowUp::LoadedGame {
                events: Vec::new(),
                tiles: None,
                direction: 8,
                hero_opacity: None,
            },
        );
        assert_eq!(host.pending_transfer(), None);
        assert_eq!(
            *warnings.borrow(),
            ["loaded position skipped: MapNotFound { map_id: 40 }"]
        );
        assert_eq!(host.player.facing, Direction::Up);
    }

    #[test]
    fn a_return_to_the_title_waits_for_the_start_map() {
        let (mut host, vfs, blank) = streamed_host();
        host.start.map_id = Some(7);
        host.start.at = (2, 2);
        host.player.facing = Direction::Left;
        host.return_to_title();
        assert_eq!(
            host.pending_transfer(),
            Some(PendingTransfer {
                target_map_id: 7,
                at: HalfPoint::of_tile(2, 2)
            })
        );
        // The start map is not on screen until it is here.
        assert_ne!(host.events.map_id, 7);
        vfs.insert("MapData/Map007.mps", blank);
        assert_eq!(host.resume_pending_transfer(), Ok(true));
        assert_eq!(host.events.map_id, 7);
        assert_eq!(host.player.facing, Direction::Down);
    }

    /// A clock the test moves by hand.
    #[derive(Default)]
    struct FakeClock(std::cell::Cell<u64>);

    impl wolf_core::play_time::MonotonicClock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0.get()
        }
    }

    fn host_with_clock() -> (EngineHost, Rc<FakeClock>) {
        let clock = Rc::new(FakeClock::default());
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.set_clock(clock.clone());
        (host, clock)
    }

    fn system(host: &EngineHost, n: u32) -> i32 {
        host.events.world.variables.system_var(n)
    }

    const FRAMES: u32 = 28;
    const SECONDS: u32 = 29;
    const MILLIS: u32 = 30;

    #[test]
    fn the_play_time_follows_the_clock_whatever_the_tick_count() {
        let (mut host, clock) = host_with_clock();
        for _ in 0..100 {
            host.step();
        }
        assert_eq!((system(&host, FRAMES), system(&host, SECONDS)), (100, 0));
        clock.0.set(1000);
        host.step();
        assert_eq!((system(&host, FRAMES), system(&host, SECONDS)), (101, 1));
        assert_eq!(system(&host, MILLIS), 1000);
        // Ten seconds in a single tick: a slow device does not slow the time.
        clock.0.set(11_000);
        host.step();
        assert_eq!((system(&host, FRAMES), system(&host, SECONDS)), (102, 11));
    }

    #[test]
    fn an_event_write_to_the_play_time_is_counted_on_from() {
        let (mut host, clock) = host_with_clock();
        clock.0.set(1000);
        host.step();
        let scope = wolf_core::variables::EventScope {
            map_id: 0,
            event_id: 0,
        };
        assert!(host.events.world.variables.set_int(scope, 9_000_029, 3600));
        clock.0.set(3000);
        host.step();
        assert_eq!(system(&host, SECONDS), 3602);
    }

    #[test]
    fn a_window_that_is_not_active_does_not_count() {
        let (mut host, clock) = host_with_clock();
        clock.0.set(2000);
        host.step();
        host.set_window_active(false);
        clock.0.set(600_000);
        host.step();
        assert_eq!(system(&host, SECONDS), 2);
        host.set_window_active(true);
        clock.0.set(601_000);
        host.step();
        assert_eq!(system(&host, SECONDS), 3);
    }

    #[test]
    fn returning_to_the_title_keeps_the_play_time() {
        let (mut host, clock) = host_with_clock();
        clock.0.set(5000);
        host.step();
        host.return_to_title();
        assert_eq!(system(&host, SECONDS), 5);
        clock.0.set(6000);
        host.step();
        assert_eq!(system(&host, SECONDS), 6);
    }
}
