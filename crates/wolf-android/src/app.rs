// crates/wolf-android/src/app.rs
//! winit application for Android: the activity's window and its presentation
//! (GPU, else softbuffer; see [`crate::presenter`]) come and go with its
//! lifecycle, a fixed 60 Hz tick loop drives the engine, and the touch gamepad
//! is drawn over each presented frame.
//!
//! Android destroys the `ANativeWindow` when the activity stops
//! (`Suspended`); drawing to it afterwards crashes the process, so the
//! presenter and the window are dropped there and rebuilt on `Resumed`. The
//! engine itself lives on across the gap.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, Ime, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, NamedKey, NativeKey};
use winit::window::{Theme, Window, WindowAttributes, WindowId};
use wolf_core::NullAudio;
use wolf_host::{
    AssetLoader, EngineHost, EntryKey, FixedTimestep, GameFiles, HudMode, InputHintMode,
    MappedPoint, MemoryPressureLevel, PlayerSettings, PointerInput, SettingsContext, SettingsNav,
    SettingsPresentation, SettingsSession,
};

use crate::audio::AudioControl;
use crate::hardware_keys::{HardwareKeys, StickDirection, StickSteps, is_pad_start, merge, pad};
use crate::importer::{ImportJob, PatchJob, RemoveJob, patch_name_for, plan_for};
use crate::input::{PadMode, PadOptions, TouchControl, TouchTracker};
use crate::launcher_scene::{LauncherEvent, LauncherScene, OptionRow, PatchRow, SavesView};
use crate::library::{GameLibrary, Session};
use crate::location::SharedFolderState;
use crate::picker::{Picked, PickedKind, Picker};
use crate::preferences::{SettingsStore, shared_folder_row};
use crate::presenter::{Presenter, PresenterError};
use crate::saves_jobs::{
    ExportDetails, SavesExportJob, SavesImportJob, SavesPlanJob, export_file_name, saves_pick_name,
};
use crate::scaler::Viewport;
use crate::soundfonts::{SoundFontError, SoundFontJob, is_soundfont_name};
use crate::text_entry::entry_key;
use wolf_host::calendar::Civil;
use wolf_host::import::ImportError;
use wolf_host::pacing::{PacingStats, PresentTimes, TickBatch};
use wolf_host::saves::{SaveError, SaveStore};
use wolf_host::{PatchError, PatchStore};
use wolf_render::HudKey;

/// The window's size when the surface is still unbound to a usable one but
/// the window now has one. On Android the window often reports `(0, 0)` at
/// `Resumed` and the system's `Resized` may never follow, which would leave
/// the screen blank for good.
fn unreported_size(
    bound: PhysicalSize<u32>,
    window: PhysicalSize<u32>,
) -> Option<PhysicalSize<u32>> {
    let usable = |size: PhysicalSize<u32>| size.width > 0 && size.height > 0;
    (!usable(bound) && usable(window)).then_some(window)
}

/// What a batch of ticks changed that the window must follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickReport {
    /// Simulation ticks that ran.
    pub ticks: u32,
    /// The input box opened (`Some(true)`) or closed (`Some(false)`) during
    /// them: the soft keyboard follows.
    pub text_entry: Option<bool>,
}

/// The BGS channels the library screen stops when a game ends (a game plays on `0..8`).
const BGS_CHANNELS: i32 = 8;

/// The rate the library follows its background work at: an import, a removal or a restore shows
/// its progress as it happens.
const LIBRARY_HZ: u32 = 60;

/// How long two fingers rest on the game before it returns to the library.
const LONG_PRESS_SECONDS: u32 = 2;

/// The frames the developer HUD's pacing line is measured over: a few seconds.
const PACING_FRAMES: usize = 240;

/// How far a finger may drift on the diagnostic panel and still tap, as a share of the screen's
/// short side.
const PANEL_TAP_SLOP: f64 = 0.04;

/// The rows of the options sheet that choose the folder of the games: the choice, and the way back
/// to the default folder while one was chosen.
fn games_folder_rows(chosen: Option<String>) -> Vec<crate::launcher_scene::SettingsRow> {
    use crate::launcher_scene::SettingsRow;
    let mut rows = vec![SettingsRow {
        label: "Change Shared Games Folder",
        value: chosen.clone().unwrap_or_else(|| "Default".to_owned()),
        choices: Vec::new(),
        tap: Some(LauncherEvent::ChangeSharedFolder),
    }];
    if chosen.is_some() {
        rows.push(SettingsRow {
            label: "Use the Default Games Folder",
            value: "EasyWolf/Games".to_owned(),
            choices: Vec::new(),
            tap: Some(LauncherEvent::UseDefaultGamesFolder),
        });
    }
    rows
}

/// Whether `url` is a page of this project's repository: the one link the app opens in the
/// browser. The repository's address followed by nothing or by a path, so a longer repository name
/// does not pass.
fn is_project_link(url: &str) -> bool {
    use wolf_host::update_check::REPOSITORY_URL;
    url.strip_prefix(REPOSITORY_URL)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The bytes of the image `picked` names, for an icon: at most
/// [`wolf_host::game_metadata::MAX_ICON_BYTES`] of them.
fn read_picked_image(picker: &dyn Picker, picked: &Picked) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let unreadable =
        |error: &dyn std::fmt::Display| format!("{} could not be read: {error}", picked.name);
    let max = wolf_host::game_metadata::MAX_ICON_BYTES;
    let source = picker.open_source(picked)?;
    let reader = source.open(0).map_err(|error| unreadable(&error))?;
    let mut bytes = Vec::new();
    reader
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(&error))?;
    if bytes.len() > max {
        return Err(format!("{} is too large for an icon.", picked.name));
    }
    Ok(bytes)
}

/// What the picker that is open is for: the answer is read accordingly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickPurpose {
    /// A game to add to the library.
    Game,
    /// A SoundFont to play MIDI music through.
    SoundFont,
    /// A patch for the game whose patches the screen shows.
    Patch,
    /// Saves to restore into the game whose saves the screen shows.
    SavesImport,
    /// An image for the icon of the game whose details sheet is open.
    Icon,
    /// The folder the games are kept in.
    GamesFolder,
}

/// The pick whose saves the player is asked about, with the game they would go to.
struct PendingSaves {
    picked: Picked,
    /// As the pick shows to the player.
    name: String,
    slug: String,
}

/// What the app shows: a running game, or the library to pick one from.
enum Mode {
    Game,
    Launcher(Box<LauncherScene>),
}

/// What tells a game still at its title screen from one being played, for
/// the Back button: nothing is lost by leaving a game whose first choice
/// window (the title menu) is still up, on the map and at the tile it began
/// on, with no choice answered since it began (or went back to its title).
#[derive(Debug, Clone, Copy)]
struct TitleWatch {
    map_id: u32,
    tile: (i32, i32),
    title_returns: u32,
    /// A choice window has been up since the game began.
    choosing: bool,
    /// One was answered or closed since.
    answered: bool,
}

impl TitleWatch {
    fn of(host: &EngineHost) -> Self {
        Self {
            map_id: host.events.map_id,
            tile: (host.player.tile_x, host.player.tile_y),
            title_returns: host.title_returns,
            choosing: false,
            answered: false,
        }
    }

    /// Follows the game one batch of ticks on.
    fn observe(&mut self, host: &EngineHost) {
        if host.title_returns != self.title_returns {
            *self = Self::of(host);
        }
        let choosing = host.events.interpreter.choices().is_some();
        self.answered |= self.choosing && !choosing;
        self.answered |= host.events.map_id != self.map_id
            || (host.player.tile_x, host.player.tile_y) != self.tile;
        self.choosing = choosing;
    }

    /// True while the game shows its title menu and nothing has been played.
    fn at_title(&self) -> bool {
        self.choosing && !self.answered
    }
}

/// The game whose overrides of the settings the modal edits, or the running game: where its
/// overrides are kept. The modal edits them only when the library keeps a file for the game.
#[derive(Debug, Clone)]
struct GameScope {
    title: String,
    slug: String,
    file: PathBuf,
}

/// The id of the notification that follows an import.
const NOTIFICATION_IMPORT: u32 = 1001;
/// The id of the notification that follows a removal.
const NOTIFICATION_REMOVE: u32 = 1002;
/// The least time between two posts of one job's notification: the system's notification service
/// is a Binder call away, and a copy reports hundreds of times a second.
const NOTIFICATION_INTERVAL: Duration = Duration::from_millis(250);
/// How often the loop wakes to follow a job while the app has no window (in the background).
const BACKGROUND_POLL: Duration = Duration::from_millis(250);

/// What was last posted to the notification of one job, so that the next post waits for a change
/// and for [`NOTIFICATION_INTERVAL`].
#[derive(Debug, Default)]
struct NoticeThrottle {
    posted: Option<(Instant, String)>,
}

impl NoticeThrottle {
    /// Whether `status` is to be posted at `now`: the first one always, then only a different one
    /// and not before the interval has passed. Remembers what it allows.
    fn allows(&mut self, now: Instant, status: &str) -> bool {
        let due = match &self.posted {
            None => true,
            Some((at, last)) => {
                last != status && now.saturating_duration_since(*at) >= NOTIFICATION_INTERVAL
            }
        };
        if due {
            self.posted = Some((now, status.to_owned()));
        }
        due
    }

    /// Forgets the job: the next one posts at once.
    fn reset(&mut self) {
        self.posted = None;
    }
}

/// How far a job is, in whole percent: of the bytes when the total is known, else of the files.
fn percent_of(progress: &wolf_host::import::Progress, by_bytes: bool) -> u32 {
    let (done, total) = if by_bytes && progress.bytes_total > 0 {
        (progress.bytes_done, progress.bytes_total)
    } else {
        (progress.files_done as u64, progress.files_total as u64)
    };
    if total == 0 {
        return 0;
    }
    u32::try_from((u128::from(done.min(total)) * 100 / u128::from(total)).min(100)).unwrap_or(100)
}

/// The line under the title of the notification of an import under way.
fn import_status(progress: &wolf_host::import::Progress) -> String {
    if progress.bytes_total > 0 {
        const MB: f64 = 1024.0 * 1024.0;
        format!(
            "{}% \u{2022} {:.1} MB / {:.1} MB ({}/{} files)",
            percent_of(progress, true),
            progress.bytes_done as f64 / MB,
            progress.bytes_total as f64 / MB,
            progress.files_done,
            progress.files_total,
        )
    } else {
        format!("Extracting files ({} files)...", progress.files_done)
    }
}

/// The line under the title of the notification of a removal under way.
fn removal_status(progress: &wolf_host::import::Progress) -> String {
    format!(
        "{}% \u{2022} Deleting files ({}/{})",
        percent_of(progress, false),
        progress.files_done,
        progress.files_total,
    )
}

/// The mobile host: touches and keys to the engine, ticked at a fixed rate,
/// each new frame presented scaled to the screen. With a [`GameLibrary`] it
/// starts as the library screen and returns to it from a game's title.
pub struct MobileApp {
    host: EngineHost,
    tracker: TouchTracker,
    /// The first finger on the game: a tap is the mouse's left button, a
    /// long press its right one.
    pointer: PointerInput,
    /// The screen's size in pixels, as the surface presents it.
    screen: (u32, u32),
    /// The keys of a hardware keyboard or controller held, which play beside the touch gamepad.
    hardware_keys: HardwareKeys,
    /// What the frozen game frame was last drawn for (the screen and the extended map), so that
    /// a frame shown behind the settings is drawn again only when one of them changes.
    frozen_frame_for: Option<((u32, u32), bool)>,
    fps: u32,
    timestep: FixedTimestep,
    /// The extra frames between ticks of a display that refreshes faster than the game ticks
    /// (the chosen target rate and its schedule); `None` presents once per tick.
    render_timestep: Option<(u32, FixedTimestep)>,
    presenter: Option<Presenter>,
    /// Pauses the host's audio while the activity is in the background.
    audio: AudioControl,
    mode: Mode,
    /// The games to pick from, when the app has a library.
    library: Option<Box<dyn GameLibrary>>,
    /// The system's file picker, which adds games to the library.
    picker: Option<Arc<dyn Picker>>,
    /// The picker is open for this purpose: its answer is polled for.
    awaiting_pick: Option<PickPurpose>,
    /// The request for the newest release that is under way, answered with its text.
    update_check: Option<std::sync::mpsc::Receiver<Option<String>>>,
    /// The game being copied into the library, if any.
    import: Option<ImportJob>,
    /// The hand-placed `.7z` / `.rar` the running import unpacks; once it is unpacked, the
    /// archive the player is asked about deleting.
    pending_archive_cleanup: Option<std::path::PathBuf>,
    /// The game being deleted from the library, if any.
    remove_job: Option<RemoveJob>,
    /// What the notification of the import shows, and when it was posted.
    import_notice: NoticeThrottle,
    /// What the notification of the removal shows, and when it was posted.
    remove_notice: NoticeThrottle,
    /// The wake lock is held, for a running import or removal.
    wake_lock_held: bool,
    /// The patch being copied into the store, if any.
    patch_job: Option<PatchJob>,
    /// The save-to dialog is open for the saves of this game (its slug).
    awaiting_create: Option<String>,
    /// The pick being read to count its saves, if any.
    saves_plan: Option<SavesPlanJob>,
    /// The pick the player is asked to confirm, or that is being read.
    saves_pending: Option<PendingSaves>,
    /// The saves being restored, if any.
    saves_import: Option<SavesImportJob>,
    /// The saves being written to a document, if any.
    saves_export: Option<SavesExportJob>,
    /// The player's settings, when the app can keep them.
    settings: Option<SettingsStore>,
    /// The SoundFont being checked and copied, if any.
    soundfont_job: Option<SoundFontJob>,
    /// The library's shared folder as it was last looked at: a change (the player allowed or
    /// revoked All files access in the system's settings) makes the library scan again.
    shared_state: SharedFolderState,
    title: TitleWatch,
    /// The fingers down on the game itself, not on a control.
    game_fingers: HashSet<u64>,
    /// Ticks that two fingers have rested on the game.
    long_press_ticks: u32,
    /// Back was pressed on the library: the app ends.
    exit_requested: bool,
    /// Hides the system bars again ([`crate::system_ui`]); run at start, on
    /// focus gain, on resume and when the screen changes size.
    system_ui: Option<Box<dyn Fn()>>,
    /// Buzzes the vibrator once ([`crate::haptics`]); run when ticks of the touch selection
    /// were made.
    haptics: Option<Box<dyn Fn()>>,
    /// The player's settings as the game applies them, and the in-game modal that edits them: the gear opens it, the game stands still while it is open.
    session: SettingsSession,
    /// The game whose overrides `session` edits while its context is [`SettingsContext::Game`]:
    /// the running game, or the one whose "Game Settings" the library opened.
    game_scope: Option<GameScope>,
    /// The fingers that went down on the gear or the modal: the settings own them until they lift.
    modal_fingers: HashSet<u64>,
    /// The overlay changed and the screen has to be drawn again, whether or not a tick ran.
    overlay_dirty: bool,
    /// Where the pointer (a mouse, or the last finger) last was, in window pixels: the wheel
    /// scrolls what is under it.
    pointer_at: (f64, f64),
    /// Whether the system asks for the light theme, `None` when the window cannot say.
    system_light: Option<bool>,
    /// The soft keyboard was raised for the library's search field.
    launcher_ime: bool,
    /// The fingers that went down on the open diagnostic panel: it owns them until they lift.
    panel_fingers: HashMap<u64, PanelFinger>,
    /// When the app began: the monotonic clock the host's frame-rate window is measured on
    /// ([`EngineHost::record_ticks`]).
    epoch: Instant,
    /// The frames the game ran and presented lately: the pacing line of the developer HUD
    /// (the present interval's p95, the late ticks and the wake-ups that caught up).
    pacing: PacingStats,
    /// The device's UI face the overlay and the library screen draw their text with.
    ui_font: Option<Arc<fontdue::Font>>,
    /// Where each finger on the screen last was: a touch that jumps to the corner of the unit
    /// square from elsewhere is the left stick of a controller ([`stick_event`]).
    touch_positions: HashMap<u64, (f64, f64)>,
    /// The left stick as steps of the library's focus and of the settings drawer's rows.
    stick_steps: StickSteps,
    /// What the running game reads, found while it plays; `None` when it is not scanned
    /// ([`ControlsScan`]).
    controls_scan: Option<ControlsScan>,
    /// What each game scanned in this run was found to read, by slug.
    controls_found: HashMap<String, wolf_core::KeyRequirements>,
}

/// The scan of the controls the running game reads, stepped a little each frame.
struct ControlsScan {
    slug: String,
    scanner: wolf_host::game_controls::ControlsScanner,
}

/// The files the scan reads each frame: a map or two, a few milliseconds.
const CONTROLS_SCAN_FILES_PER_FRAME: usize = 2;

/// A finger on the diagnostic panel: a tap that stays put presses what is under where it
/// landed when it lifts, a drag scrolls the list.
#[derive(Debug, Clone, Copy)]
struct PanelFinger {
    /// Where the finger landed.
    start: (f64, f64),
    /// The y the last scrolled line was measured from.
    anchor_y: f64,
    /// Where the finger last panned the rows sideways from.
    anchor_x: f64,
    /// The finger scrolled: its lift is not a tap.
    scrolled: bool,
}

/// What a patch's dialog asks of the store.
#[derive(Debug, Clone, Copy)]
enum PatchChange {
    Toggle,
    /// One place up (true) or down.
    Move(bool),
    Remove,
}

/// The seconds since 1970-01-01 UTC now; 0 if the clock is set before that.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// "1 file", "12 files".
fn files_text(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

/// The rows of the patches screen for the patches of game `slug`: the store's list, top first.
fn patch_rows(store: &PatchStore, slug: &str) -> Vec<PatchRow> {
    store
        .list(slug)
        .into_iter()
        .map(|entry| PatchRow {
            name: entry.name,
            enabled: entry.enabled,
        })
        .collect()
}

/// Whether a tap or a drag on a script screen is read by probing a copy of the game: a tap
/// selects the item under the finger and a second tap confirms, a drag moves the selection with the
/// finger ([`EngineHost::probe_taps`]), an `EASYWolf` host option. On here; not persisted, the
/// player settings (P4) will make it a saved choice.
const PROBE_TAPS: bool = true;

/// What the settings modal does for `key`, as a hardware keyboard, a controller or the Back button
/// sends it. The arrows of a keyboard are named keys, but the D-pad of a controller arrives as
/// `KEYCODE_DPAD_*` ([`pad::DPAD_UP`] to [`pad::DPAD_CENTER`]). With `swapped` (the right button
/// confirms) A goes back and B confirms.
fn settings_nav(key: &Key, swapped: bool) -> Option<SettingsNav> {
    let (confirm, back) = if swapped {
        (pad::B, pad::A)
    } else {
        (pad::A, pad::B)
    };
    match key {
        Key::Unidentified(NativeKey::Android(code)) if *code == confirm => {
            Some(SettingsNav::Confirm)
        }
        Key::Unidentified(NativeKey::Android(code)) if *code == back => Some(SettingsNav::Back),
        Key::Unidentified(NativeKey::Android(pad::L1)) => Some(SettingsNav::PrevTab),
        Key::Unidentified(NativeKey::Android(pad::R1)) => Some(SettingsNav::NextTab),
        Key::Unidentified(NativeKey::Android(pad::SELECT)) => Some(SettingsNav::ResetDefaults),
        Key::Unidentified(NativeKey::Android(pad::DPAD_UP)) => Some(SettingsNav::Up),
        Key::Unidentified(NativeKey::Android(pad::DPAD_DOWN)) => Some(SettingsNav::Down),
        Key::Unidentified(NativeKey::Android(pad::DPAD_LEFT)) => Some(SettingsNav::Left),
        Key::Unidentified(NativeKey::Android(pad::DPAD_RIGHT)) => Some(SettingsNav::Right),
        Key::Unidentified(NativeKey::Android(pad::DPAD_CENTER)) => Some(SettingsNav::Confirm),
        Key::Named(NamedKey::ArrowUp) => Some(SettingsNav::Up),
        Key::Named(NamedKey::ArrowDown) => Some(SettingsNav::Down),
        Key::Named(NamedKey::ArrowLeft) => Some(SettingsNav::Left),
        Key::Named(NamedKey::ArrowRight) => Some(SettingsNav::Right),
        Key::Named(NamedKey::Enter | NamedKey::Space) => Some(SettingsNav::Confirm),
        Key::Named(NamedKey::BrowserBack | NamedKey::Escape) => Some(SettingsNav::Back),
        Key::Named(NamedKey::Tab | NamedKey::PageDown) => Some(SettingsNav::NextTab),
        Key::Named(NamedKey::PageUp) => Some(SettingsNav::PrevTab),
        Key::Named(NamedKey::Delete) => Some(SettingsNav::ResetDefaults),
        _ => None,
    }
}

/// A touch that is the left stick of a controller, as the position the stick is at: winit hands
/// the stick over as a touch whose position is the stick's axes, each from -1 to 1 (y is positive
/// downward), and which never lands, so it is a move of a finger the screen has not seen land, or a
/// move that jumps from where the finger was. Its release is a lift of such a finger. `known` is
/// where the finger `id` last was, if the screen has seen it land.
fn stick_event(known: Option<(f64, f64)>, phase: TouchPhase, x: f64, y: f64) -> Option<(f64, f64)> {
    /// A finger cannot move this far between two events of the screen's pixels.
    const TELEPORT: f64 = 4.0;
    match phase {
        TouchPhase::Moved if x.abs() <= 1.0 && y.abs() <= 1.0 => {
            let far = known.is_none_or(|(kx, ky)| (kx - x).hypot(ky - y) > TELEPORT);
            far.then_some((x, y))
        }
        TouchPhase::Ended | TouchPhase::Cancelled if known.is_none() => Some((0.0, 0.0)),
        _ => None,
    }
}

/// What a key does on the library screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LauncherKey {
    /// Moves the focus: the D-pad, the arrows.
    Focus(i32, i32),
    /// A, Enter: starts the game under the focus, or answers the sheet that is up.
    Confirm,
    /// B, Escape: closes the sheet or the search.
    Cancel,
    /// X: the search row.
    Search,
    /// Y: the sheet of the game under the focus.
    Details,
    /// Select: the shelf or the list.
    Layout,
    /// L1 and R1: the order of the games (`true` steps on).
    Sort(bool),
}

/// What `key` does on the library screen. The arrows of a keyboard are named keys, but the D-pad of
/// a controller arrives as `KEYCODE_DPAD_*` ([`pad::DPAD_UP`] to [`pad::DPAD_CENTER`]). With
/// `swapped` (the right button confirms) B confirms and A cancels.
fn launcher_key(key: &Key, swapped: bool) -> Option<LauncherKey> {
    let (confirm, cancel) = if swapped {
        (pad::B, pad::A)
    } else {
        (pad::A, pad::B)
    };
    match key {
        Key::Named(NamedKey::ArrowLeft) => Some(LauncherKey::Focus(-1, 0)),
        Key::Named(NamedKey::ArrowRight) => Some(LauncherKey::Focus(1, 0)),
        Key::Named(NamedKey::ArrowUp) => Some(LauncherKey::Focus(0, -1)),
        Key::Named(NamedKey::ArrowDown) => Some(LauncherKey::Focus(0, 1)),
        Key::Named(NamedKey::Enter) => Some(LauncherKey::Confirm),
        Key::Named(NamedKey::Escape) => Some(LauncherKey::Cancel),
        Key::Unidentified(NativeKey::Android(code)) if *code == confirm => {
            Some(LauncherKey::Confirm)
        }
        Key::Unidentified(NativeKey::Android(code)) if *code == cancel => Some(LauncherKey::Cancel),
        Key::Unidentified(NativeKey::Android(pad::DPAD_LEFT)) => Some(LauncherKey::Focus(-1, 0)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_RIGHT)) => Some(LauncherKey::Focus(1, 0)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_UP)) => Some(LauncherKey::Focus(0, -1)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_DOWN)) => Some(LauncherKey::Focus(0, 1)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_CENTER)) => Some(LauncherKey::Confirm),
        Key::Unidentified(NativeKey::Android(pad::X)) => Some(LauncherKey::Search),
        Key::Unidentified(NativeKey::Android(pad::Y)) => Some(LauncherKey::Details),
        Key::Unidentified(NativeKey::Android(pad::SELECT)) => Some(LauncherKey::Layout),
        Key::Unidentified(NativeKey::Android(pad::L1)) => Some(LauncherKey::Sort(false)),
        Key::Unidentified(NativeKey::Android(pad::R1)) => Some(LauncherKey::Sort(true)),
        _ => None,
    }
}

/// The hints the library shows once `key` is pressed: the keys of a keyboard hint at the keyboard
/// bindings, the buttons of a controller (which Android reports as unidentified keys with their
/// `KEYCODE_BUTTON_*` code) at the controller's, and so does its D-pad (`KEYCODE_DPAD_*`). The
/// system's keys (Back, the volume) say nothing of what the player holds.
fn hint_mode_for(key: &Key) -> Option<InputHintMode> {
    /// `KEYCODE_BUTTON_A` to `KEYCODE_BUTTON_MODE`.
    const GAMEPAD_BUTTONS: std::ops::RangeInclusive<u32> = 96..=110;
    /// `KEYCODE_DPAD_UP` to `KEYCODE_DPAD_CENTER`.
    const GAMEPAD_DPAD: std::ops::RangeInclusive<u32> = pad::DPAD_UP..=pad::DPAD_CENTER;
    match key {
        Key::Named(
            NamedKey::BrowserBack
            | NamedKey::AudioVolumeUp
            | NamedKey::AudioVolumeDown
            | NamedKey::AudioVolumeMute,
        ) => None,
        Key::Unidentified(NativeKey::Android(code))
            if GAMEPAD_BUTTONS.contains(code) || GAMEPAD_DPAD.contains(code) =>
        {
            Some(InputHintMode::Controller)
        }
        Key::Unidentified(_) => None,
        Key::Named(_) | Key::Character(_) | Key::Dead(_) => Some(InputHintMode::Keyboard),
    }
}

/// Android's density-independent pixel is 1/160 inch; an inch is 25.4 mm.
const DP_PER_INCH: f64 = 160.0;
const MM_PER_INCH: f64 = 25.4;

/// A small synthetic game, standing in for the engine while the library shows.
/// How hard Android asks the app to give memory back, for the `level` its `onTrimMemory` callback
/// gets (`ComponentCallbacks2.TRIM_MEMORY_*`); `None` for a level that asks for nothing (below
/// `TRIM_MEMORY_RUNNING_MODERATE`, 5).
///
/// - 5 to 9 (`RUNNING_MODERATE`): [`MemoryPressureLevel::Moderate`].
/// - 10 to 15 (`RUNNING_LOW`, `RUNNING_CRITICAL`): [`MemoryPressureLevel::Critical`].
/// - 20 and above (`UI_HIDDEN`, and the background levels `BACKGROUND`, `MODERATE`, `COMPLETE`):
///   [`MemoryPressureLevel::Hidden`].
///
/// The levels between (16 to 19) are none Android sends and ask for nothing.
pub fn memory_pressure_for_trim_level(level: i32) -> Option<MemoryPressureLevel> {
    match level {
        5..=9 => Some(MemoryPressureLevel::Moderate),
        10..=15 => Some(MemoryPressureLevel::Critical),
        20.. => Some(MemoryPressureLevel::Hidden),
        _ => None,
    }
}

fn idle_host() -> EngineHost {
    EngineHost::new(AssetLoader::load_from(None))
}

/// `host` as the touch screen drives it: keyboard inputs open the input box,
/// the windows and their text are drawn at the screen's resolution, a tap
/// on a message or a choice presses for a game that ignores the mouse, and on
/// a script screen waiting for the basic keys a swipe presses a direction and
/// a tap presses Confirm (touch navigation).
fn prepared(mut host: EngineHost) -> EngineHost {
    host.interactive_text_input = true;
    host.tap_assist = true;
    host.touch_navigation = true;
    host.probe_taps = PROBE_TAPS;
    host.use_high_res_ui();
    host
}

impl MobileApp {
    /// The mobile host for `host`, ticking at `fps`: keyboard inputs
    /// (command 122 source 3) open the input box and wait for the player.
    pub fn new(host: EngineHost, fps: u32) -> Self {
        let host = prepared(host);
        // The touch screen has always assisted taps; the defaults keep that on every target.
        let session = SettingsSession::new(PlayerSettings {
            tap_assist: true,
            ..PlayerSettings::default()
        });
        let epoch = Instant::now();
        let mut app = Self {
            title: TitleWatch::of(&host),
            host,
            tracker: TouchTracker::new(0, 0),
            pointer: PointerInput::new(),
            screen: (0, 0),
            hardware_keys: HardwareKeys::default(),
            frozen_frame_for: None,
            fps,
            timestep: FixedTimestep::new(fps, epoch),
            render_timestep: None,
            presenter: None,
            audio: AudioControl::default(),
            mode: Mode::Game,
            library: None,
            picker: None,
            awaiting_pick: None,
            update_check: None,
            import: None,
            pending_archive_cleanup: None,
            remove_job: None,
            import_notice: NoticeThrottle::default(),
            remove_notice: NoticeThrottle::default(),
            wake_lock_held: false,
            patch_job: None,
            awaiting_create: None,
            saves_plan: None,
            saves_pending: None,
            saves_import: None,
            saves_export: None,
            settings: None,
            soundfont_job: None,
            shared_state: SharedFolderState::Hidden,
            game_fingers: HashSet::new(),
            long_press_ticks: 0,
            exit_requested: false,
            system_ui: None,
            haptics: None,
            session,
            game_scope: None,
            modal_fingers: HashSet::new(),
            overlay_dirty: false,
            pointer_at: (0.0, 0.0),
            system_light: None,
            launcher_ime: false,
            panel_fingers: HashMap::new(),
            epoch,
            pacing: PacingStats::new(PACING_FRAMES),
            ui_font: None,
            touch_positions: HashMap::new(),
            stick_steps: StickSteps::default(),
            controls_scan: None,
            controls_found: HashMap::new(),
        };
        app.install_settings();
        app
    }

    /// Draws the app's own text (the settings modal, the HUD, the library screen) with `font`, a
    /// face of the device ([`wolf_host::FontLibrary::system_ui_font`]); `None`, or a character the
    /// face lacks, is the built-in 8x8 font.
    pub fn set_ui_font(&mut self, font: Option<Arc<fontdue::Font>>) {
        self.session.set_font(font.clone());
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_font(font.clone());
        }
        self.ui_font = font;
        self.overlay_dirty = true;
    }

    /// Sets what hides the system bars: `apply` runs whenever the activity
    /// may have shown them again (start, resume, focus gain, a new screen
    /// size).
    pub fn set_system_ui(&mut self, apply: impl Fn() + 'static) {
        self.system_ui = Some(Box::new(apply));
    }

    /// Sets what buzzes the vibrator, run once for the haptic ticks of a frame
    /// ([`EngineHost::take_haptics`]) while the player's haptics setting is on.
    pub fn set_haptics(&mut self, buzz: impl Fn() + 'static) {
        self.haptics = Some(Box::new(buzz));
    }

    fn buzz_for_haptics(&mut self) {
        let ticks = self.host.take_haptics();
        if crate::haptics::wants_buzz(ticks, self.session.settings().haptics)
            && let Some(buzz) = &self.haptics
        {
            buzz();
        }
    }

    /// The player's settings as the app holds them now.
    pub fn player_settings(&self) -> &PlayerSettings {
        self.session.settings()
    }

    /// Puts the player's settings to work: the gamepad's size, side and look, then what the host
    /// owns (volumes, tap switches, no-clip). Cheap enough to run on every tick.
    fn apply_settings(&mut self) {
        let options = PadOptions::from_settings(self.session.settings());
        if *self.tracker.options() != options {
            self.tracker.set_options(options);
        }
        let swapped = self.session.settings().pad_confirm_cancel_swap;
        self.hardware_keys.set_confirm_cancel_swap(swapped);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_pad_swap(swapped);
        }
        self.session
            .sync_host(&mut self.host, self.hardware_keys.no_clip());
        self.pointer.set_long_press_ms(self.host.long_press_ms);
        self.pointer
            .set_touch_conversion(self.host.touch_conversion());
    }

    /// Puts the volume settings in front of the host's audio. The new host starts from a clean
    /// slate, so everything is applied again.
    fn install_settings(&mut self) {
        let inner = std::mem::replace(&mut self.host.audio, Box::new(NullAudio));
        self.host.audio = self.session.wrap_audio(inner);
        self.session.rebind();
        self.apply_settings();
    }

    /// Writes the settings to their file when an edit is waiting. `held` is a finger still on the
    /// modal, which defers the write so a slider drag saves once.
    fn save_settings(&mut self, held: bool) {
        if !self.session.take_save(held) {
            return;
        }
        let edited = self.session.settings().clone();
        let Some(store) = &mut self.settings else {
            return;
        };
        // A game's settings write only what differs from the system's, to the game's own file;
        // the system's go to theirs.
        let result = match (self.session.context(), &self.game_scope) {
            (SettingsContext::Game { .. }, Some(scope)) => edited
                .save_override(store.settings(), &scope.file)
                .map_err(|error| format!("The game's settings could not be saved: {error}")),
            _ => store.save_settings(edited),
        };
        if let Err(message) = result {
            log::warn!("{message}");
        }
    }

    /// The settings the modal edits now: the system's, with the overrides of the game in
    /// [`Self::game_scope`] over them while the context is that game's.
    fn effective_settings(&self) -> Option<PlayerSettings> {
        let base = self.settings.as_ref()?.settings();
        Some(match (self.session.context(), &self.game_scope) {
            (SettingsContext::Game { .. }, Some(scope)) => {
                PlayerSettings::load_override(base, &scope.file)
            }
            _ => base.clone(),
        })
    }

    /// Puts the modal back on the system settings, after the game's were saved: the library shows
    /// them, and the next game's overrides are read when it is opened.
    fn leave_game_scope(&mut self) {
        self.game_scope = None;
        self.session.set_context(SettingsContext::System, false);
        self.adopt_stored_settings();
    }

    /// Drops the overrides of the game whose settings the library opened, and shows the system
    /// settings in the modal, which stays open.
    fn reset_game_settings(&mut self) {
        if let Some(scope) = &self.game_scope
            && let Err(error) = wolf_host::settings::delete_override(&scope.file)
        {
            log::warn!("The game's settings could not be reset: {error}");
        }
        if let Some(store) = &self.settings {
            self.session.apply_defaults(store.settings().clone());
        }
    }

    /// Saves whatever is left, at the moments the app can end without notice.
    fn flush_settings(&mut self) {
        self.save_settings(false);
    }

    /// Takes the settings the library screen's jobs wrote to the store as the player's.
    fn adopt_stored_settings(&mut self) {
        if let Some(settings) = self.effective_settings() {
            self.session.adopt(settings);
        }
    }

    /// The modal opened or closed, or an edit was made: the game lets go of its fingers when the
    /// modal opens, the settings reach the host, and the screen is drawn again.
    fn settings_touched(&mut self, was_open: bool) {
        // "Reset to Defaults" of a game's settings, opened from the library, drops the overrides
        // and keeps the modal open on the system settings.
        if self.session.take_reset_to_defaults() {
            self.reset_game_settings();
        }
        // "Return to Launcher" ends the game for the library; with no library to return to the
        // press only closes the modal.
        if self.session.take_return_to_launcher()
            && self.library.is_some()
            && matches!(self.mode, Mode::Game)
        {
            self.show_library();
            return;
        }
        self.serve_about();
        let open = self.session.is_open();
        if open && !was_open {
            self.release_touches();
        }
        self.apply_settings();
        self.save_settings(open && !self.modal_fingers.is_empty());
        // The library's modal is closed: a game's settings were opened over it, and the system's
        // are what it shows again.
        if !open
            && matches!(self.mode, Mode::Launcher(_))
            && matches!(self.session.context(), SettingsContext::Game { .. })
        {
            self.leave_game_scope();
        }
        self.overlay_dirty = true;
    }

    /// A touch for the settings: true when the settings own this finger (it began on the gear or
    /// on the modal), so the game never sees it.
    fn settings_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) -> bool {
        let (width, height) = self.screen;
        #[allow(clippy::cast_possible_truncation)]
        let (px, py) = (x.round() as i32, y.round() as i32);
        // Every phase of a touch on the open modal draws it again, whether or not it changed
        // anything: on the library screen no tick comes to do it, and a frame the pointer
        // changed (a pressed tint, a lifted finger) must reach the glass.
        if self.session.is_open() || self.modal_fingers.contains(&id) {
            self.overlay_dirty = true;
        }
        match phase {
            TouchPhase::Started => {
                let was_open = self.session.is_open();
                if !self.session.press(px, py, width, height) {
                    return false;
                }
                // The finger stays the settings' until it lifts, even when this press closed the
                // modal, so the game never sees half a touch.
                self.modal_fingers.insert(id);
                self.settings_touched(was_open);
                true
            }
            TouchPhase::Moved if self.modal_fingers.contains(&id) => {
                // A drag over a slider sets it where the finger is and edits nothing else; once the
                // modal is closed the finger does nothing.
                if self.session.drag(px, py, width, height) {
                    self.settings_touched(true);
                }
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled if self.modal_fingers.remove(&id) => {
                // Lifting is what activates a button, a switch or a tab; a finger the system took
                // back activates nothing.
                if phase == TouchPhase::Ended {
                    self.session.release(px, py, width, height);
                } else {
                    self.session.cancel();
                }
                let open = self.session.is_open();
                self.settings_touched(open);
                true
            }
            _ => false,
        }
    }

    /// A touch for the open diagnostic panel. A finger that lands while it is open is the panel's
    /// until it lifts: it scrolls the list by dragging, and a tap that stays put presses a tab,
    /// the close box or a page button when it lifts. The fingers still count toward the
    /// three-finger tap, which steps the panel to its next tab, so a tap of three never presses
    /// anything.
    fn panel_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        self.overlay_dirty = true;
        match phase {
            TouchPhase::Started => {
                self.tracker.press(id, x, y);
                self.panel_fingers.insert(
                    id,
                    PanelFinger {
                        start: (x, y),
                        anchor_y: y,
                        anchor_x: x,
                        scrolled: false,
                    },
                );
                if self.tracker.is_hud_gesture() {
                    self.pointer.release_all();
                }
            }
            TouchPhase::Moved => {
                self.tracker.moved(id, x, y);
                let Some(finger) = self.panel_fingers.get(&id).copied() else {
                    return;
                };
                #[allow(clippy::cast_possible_truncation)]
                let (dx, dy) = (
                    (x - finger.anchor_x).round() as i32,
                    (y - finger.anchor_y).round() as i32,
                );
                if self.tracker.is_hud_gesture() {
                    return;
                }
                // The stronger of the two drags is the one that moves the panel, so a finger
                // going down a list is not also panning it by its wobble sideways.
                let max_pan = self.session.hud_max_pan();
                let moved = if dx.abs() > dy.abs() {
                    self.host.hud_pan(dx, max_pan).then_some(true)
                } else {
                    self.host.hud_drag(dy).then_some(false)
                };
                if let (Some(sideways), Some(finger)) = (moved, self.panel_fingers.get_mut(&id)) {
                    if sideways {
                        finger.anchor_x = x;
                    } else {
                        finger.anchor_y = y;
                    }
                    finger.scrolled = true;
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(finger) = self.panel_fingers.remove(&id) else {
                    return;
                };
                let gesture = self.tracker.is_hud_gesture();
                self.tracker.release(id);
                if self.tracker.take_hud_tap() {
                    self.host.hud.cycle();
                    self.pointer.release_all();
                    return;
                }
                let (width, height) = self.screen;
                let slop = f64::from(width.min(height)) * PANEL_TAP_SLOP;
                let drift = (x - finger.start.0).hypot(y - finger.start.1);
                if phase == TouchPhase::Ended && !gesture && !finger.scrolled && drift <= slop {
                    #[allow(clippy::cast_possible_truncation)]
                    let (px, py) = (finger.start.0.round() as i32, finger.start.1.round() as i32);
                    self.host.hud.handle_click(px, py, width, height);
                }
            }
        }
    }

    fn reapply_system_ui(&self) {
        if let Some(apply) = &self.system_ui {
            apply();
        }
    }

    /// The app that opens on the games of `library`; picking one starts it,
    /// and it returns to the list from the game's title.
    pub fn launcher(mut library: Box<dyn GameLibrary>) -> Self {
        let games = library.scan();
        let mut app = Self::new(idle_host(), 60);
        app.mode = Mode::Launcher(Box::new(LauncherScene::new(games, 0, 0)));
        app.shared_state = library.shared_folder();
        app.library = Some(library);
        app.sync_patches();
        app.sync_saves();
        app.sync_location();
        app
    }

    /// Sets the file picker the library's Add game button opens.
    pub fn set_picker(&mut self, picker: Arc<dyn Picker>) {
        self.picker = Some(picker);
        self.setup_about();
    }

    /// Gives the settings the About section when the picker can open a link and fetch the newest
    /// release: the version, the repository button and the check.
    fn setup_about(&mut self) {
        // A game packaged in its own APK has no library, and says nothing of this app's releases.
        let has = |ask: fn(&dyn Picker) -> bool| {
            self.library.is_some() && self.picker.as_ref().is_some_and(|picker| ask(&**picker))
        };
        let (links, updates) = (has(|p| p.can_open_url()), has(|p| p.can_fetch_release()));
        self.session
            .set_about((links || updates).then(|| wolf_host::About {
                version: wolf_host::update_check::APP_VERSION.to_owned(),
                links,
                updates,
            }));
    }

    /// The look for a newer release that the app makes by itself when it starts: only if the
    /// player left "Check for Updates Automatically" on, and at most once a day. The button of
    /// the About section is not held to either.
    pub fn auto_check_for_updates(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.auto_check_for_updates_at(now);
    }

    /// [`Self::auto_check_for_updates`] at the Unix time `now`, in seconds.
    fn auto_check_for_updates_at(&mut self, now: u64) {
        let Some(store) = &mut self.settings else {
            return;
        };
        if !store.settings().update_check_due(now) {
            return;
        }
        let can_fetch = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.can_fetch_release());
        if !can_fetch || self.update_check.is_some() {
            return;
        }
        // Written first: a check that fails (no network) still counts, or an offline phone would
        // ask at every start.
        if let Err(message) = store.set_last_update_check(now) {
            log::warn!("{message}");
        }
        self.check_for_updates();
    }

    /// Looks for a newer release in the background and tells the About section how it went. Does
    /// nothing while a look is under way or where the platform cannot reach the web.
    pub fn check_for_updates(&mut self) {
        if self.update_check.is_some() {
            return;
        }
        let Some(picker) = self
            .picker
            .clone()
            .filter(|picker| picker.can_fetch_release())
        else {
            return;
        };
        self.session
            .set_update_status(wolf_host::update_check::UpdateStatus::Checking);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // The app may be gone when the answer comes: nobody to tell.
            let _ = sender.send(picker.fetch_latest_release());
        });
        self.update_check = Some(receiver);
        self.overlay_dirty = true;
    }

    /// Takes the answer of the check for a newer release when it has come.
    fn poll_update_check(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(receiver) = &self.update_check else {
            return;
        };
        let status = match receiver.try_recv() {
            Ok(answer) => answer.map_or(wolf_host::update_check::UpdateStatus::Failed, |json| {
                wolf_host::update_check::status_for(&json, wolf_host::update_check::APP_VERSION)
            }),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => wolf_host::update_check::UpdateStatus::Failed,
        };
        self.update_check = None;
        self.session.set_update_status(status);
        self.overlay_dirty = true;
    }

    /// Does what the About section asked: opens the link, looks for a newer release.
    fn serve_about(&mut self) {
        if let Some(url) = self.session.take_open_url() {
            match &self.picker {
                Some(picker) if is_project_link(&url) => picker.open_url(&url),
                _ => log::warn!("a link was not opened: {url}"),
            }
        }
        if self.session.take_update_check() {
            self.check_for_updates();
        }
        match self.session.take_storage_request() {
            Some(wolf_host::StorageRequest::Change) => {
                if let Some(picker) = &self.picker {
                    picker.pick_folder();
                    self.awaiting_pick = Some(PickPurpose::GamesFolder);
                } else {
                    self.say("Choosing a folder is not possible here.");
                }
            }
            Some(wolf_host::StorageRequest::UseDefault) => self.use_games_dir(None),
            None => {}
        }
    }

    /// Gives the settings the Storage card where the library can keep its games in a folder the
    /// player chooses: the folder in use, and whether the player chose it.
    fn setup_storage(&mut self) {
        let storage = self
            .library
            .as_ref()
            .filter(|library| library.can_choose_games_dir())
            .map(|_| {
                let chosen = self
                    .settings
                    .as_ref()
                    .and_then(|store| store.settings().shared_games_dir.clone());
                wolf_host::Storage {
                    custom: chosen.is_some(),
                    folder: chosen.unwrap_or_else(|| "EasyWolf/Games".to_owned()),
                }
            });
        self.session.set_storage(storage);
    }

    /// Keeps the player's settings in `file`, and the SoundFont they choose in the folder
    /// `soundfonts_dir`. The settings are read now; a missing or corrupt file gives the defaults.
    pub fn set_settings(&mut self, file: std::path::PathBuf, soundfonts_dir: std::path::PathBuf) {
        let store = SettingsStore::load(file, soundfonts_dir);
        self.session.adopt(store.settings().clone());
        let chosen = store.settings().shared_games_dir.clone();
        self.settings = Some(store);
        self.sync_favorites();
        self.setup_about();
        self.setup_storage();
        // The folder the player chose for the games last time.
        if let (Some(dir), Some(library)) = (chosen, &mut self.library)
            && library.set_custom_games_dir(Some(PathBuf::from(dir)))
        {
            library.prepare();
            self.refresh_games();
        }
        // A packaged game is running already: its audio and gamepad follow the file now.
        self.apply_settings();
        self.refresh_settings();
    }

    /// True while the library is showing instead of a game.
    pub fn is_launcher(&self) -> bool {
        matches!(self.mode, Mode::Launcher(_))
    }

    /// The library screen, while it shows.
    pub fn scene(&self) -> Option<&LauncherScene> {
        match &self.mode {
            Mode::Launcher(scene) => Some(scene),
            Mode::Game => None,
        }
    }

    /// True once Back was pressed on the library: the app should end.
    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    /// True once the app should end: Back on the library, or the one packaged game's `ExitGame`.
    pub fn wants_exit(&self) -> bool {
        self.exit_requested || self.host.should_exit
    }

    /// Starts the game at `index` of the library screen. One that cannot be
    /// read keeps the library up with the reason at the bottom.
    pub fn start_game(&mut self, index: usize) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let (Some(game), Some(library)) = (scene.games().get(index).cloned(), &mut self.library)
        else {
            return;
        };
        if game.is_installable {
            // An archive is not played in place: Confirm on its card unpacks it.
            self.install_game(index);
            return;
        }
        let scope = library.settings_file(&game).map(|file| GameScope {
            title: game.title.clone(),
            slug: game.slug.clone(),
            file,
        });
        let cache = library.controls_cache();
        let known = self
            .controls_found
            .get(&game.slug)
            .copied()
            .or_else(|| cache.as_ref()?.load(&game.slug));
        // A game not yet scanned is scanned while it plays; the pad shows every button until then.
        let scan_files = if known.is_none() {
            library.scan_files(&game)
        } else {
            None
        };
        match library.start(&game) {
            Ok(session) => {
                self.begin(session, scope);
                self.begin_controls(&game.slug, known, scan_files);
            }
            Err(message) => scene.set_message(Some(format!("{}: {message}", game.title))),
        }
    }

    /// Sets the pad for the game that began: from what is known of it, else from a scan that the
    /// frames of the game step.
    fn begin_controls(
        &mut self,
        slug: &str,
        known: Option<wolf_core::KeyRequirements>,
        files: Option<Rc<dyn GameFiles>>,
    ) {
        self.controls_scan = None;
        match known {
            Some(found) => {
                self.controls_found.insert(slug.to_owned(), found);
                self.tracker.set_mode(PadMode::of(&found));
            }
            None => {
                self.tracker.set_mode(PadMode::Classic);
                self.controls_scan = files.map(|files| ControlsScan {
                    slug: slug.to_owned(),
                    scanner: wolf_host::game_controls::ControlsScanner::new(files),
                });
            }
        }
    }

    /// Reads a few more files of the running game's scan; once it is done the pad follows it and
    /// the result is kept so the game is not scanned again.
    fn step_controls_scan(&mut self) {
        let Some(scan) = &mut self.controls_scan else {
            return;
        };
        let Some(found) = scan.scanner.step(CONTROLS_SCAN_FILES_PER_FRAME) else {
            // A game with nothing to read stays as it is: every button.
            if scan.scanner.progress() >= 1.0 {
                self.controls_scan = None;
            }
            return;
        };
        let Some(scan) = self.controls_scan.take() else {
            return;
        };
        if let Some(cache) = self
            .library
            .as_ref()
            .and_then(|library| library.controls_cache())
            && let Err(error) = cache.save(&scan.slug, found)
        {
            log::warn!("The controls of {} were not kept: {error}", scan.slug);
        }
        self.controls_found.insert(scan.slug, found);
        self.tracker.set_mode(PadMode::of(&found));
    }

    /// Tells the details sheet of game `index` what the game reads, when that is known.
    fn show_controls_for(&mut self, index: usize) {
        let Some(slug) = self
            .scene()
            .and_then(|scene| scene.games().get(index))
            .map(|game| game.slug.clone())
        else {
            return;
        };
        let found = self
            .controls_found
            .get(&slug)
            .copied()
            .or_else(|| self.library.as_ref()?.controls_cache()?.load(&slug));
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_controls(&slug, found.map(|found| found.summary()).as_deref());
        }
    }

    /// Runs `session` in place of whatever showed. `scope` is where the game's overrides of the
    /// settings are kept: the game runs with them over the system's, and its gear edits them.
    fn begin(&mut self, session: Session, scope: Option<GameScope>) {
        self.release_touches();
        match &scope {
            Some(scope) => self.session.set_context(
                SettingsContext::Game {
                    title: scope.title.clone(),
                    game_id: scope.slug.clone(),
                },
                true,
            ),
            None => self.session.set_context(SettingsContext::System, true),
        }
        self.game_scope = scope;
        self.adopt_stored_settings();
        self.session.close();
        self.session
            .set_presentation(SettingsPresentation::SideDrawer);
        self.modal_fingers.clear();
        self.panel_fingers.clear();
        self.host = prepared(session.host);
        self.install_settings();
        self.title = TitleWatch::of(&self.host);
        self.audio = session.audio;
        self.fps = session.fps;
        self.timestep = FixedTimestep::new(session.fps, Instant::now());
        self.render_timestep = None;
        self.pacing = PacingStats::new(PACING_FRAMES);
        self.mode = Mode::Game;
        self.host.set_window_active(self.presenter.is_some());
        if self.presenter.is_some() {
            self.audio.resume();
        }
        self.request_redraw();
    }

    /// Ends the running game and shows the library again, rescanned. The
    /// engine is dropped: its audio stops and its textures are freed.
    pub fn show_library(&mut self) {
        let Some(library) = &mut self.library else {
            return;
        };
        let games = library.scan();
        self.flush_settings();
        self.session.close();
        // The game's settings are a drawer; the library's are one too when the window is wide
        // enough, and a dialog in the middle of a narrow portrait screen.
        self.set_library_presentation();
        self.leave_game_scope();
        self.modal_fingers.clear();
        self.panel_fingers.clear();
        self.release_touches();
        self.controls_scan = None;

        // The game's music must not outlive it: stop every sink, and let go of the volume handle
        // that keeps the audio engine (and its output stream) alive.
        self.host.audio.stop_bgm();
        for channel in 0..BGS_CHANNELS {
            self.host.audio.stop_bgs(channel);
        }
        self.host.audio.stop_sounds(None);
        self.audio.pause();
        self.session.clear_audio();

        self.host = idle_host();
        self.audio = AudioControl::default();
        let mut scene = LauncherScene::new(games, self.screen.0, self.screen.1);
        scene.set_font(self.ui_font.clone());
        scene.set_ui_scale(self.session.settings().ui_scale);
        scene.set_theme(self.session.settings().theme_mode, self.system_light);
        self.mode = Mode::Launcher(Box::new(scene));
        // The library follows its background work (an import, a removal, a restore) at 60 Hz,
        // whatever pace the game it replaces ran at.
        self.timestep = FixedTimestep::new(LIBRARY_HZ, Instant::now());
        self.sync_favorites();
        self.sync_patches();
        self.sync_saves();
        self.sync_location();
        self.refresh_settings();
        self.request_redraw();
    }

    /// The system's theme as the window reports it (`None` when it cannot): for the player whose
    /// theme mode is "System".
    fn set_system_theme(&mut self, theme: Option<Theme>) {
        self.system_light = theme.map(|theme| theme == Theme::Light);
        self.session.set_system_light(self.system_light);
    }

    /// A turn of the mouse wheel (or a trackpad scroll): the open settings' page under the
    /// pointer scrolls, else the library's list. A line is 48 pixels.
    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * 48.0, y * 48.0),
            #[allow(clippy::cast_possible_truncation)]
            MouseScrollDelta::PixelDelta(position) => (position.x as f32, position.y as f32),
        };
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (
            self.pointer_at.0.round() as i32,
            self.pointer_at.1.round() as i32,
        );
        let (width, height) = self.screen;
        let took = if self.session.is_open() {
            self.session.scroll(x, y, dx, dy, width, height)
        } else if let Mode::Launcher(scene) = &mut self.mode {
            scene.scroll(x, y, dx, dy)
        } else {
            false
        };
        if took {
            self.overlay_dirty = true;
        }
    }

    /// Opens the settings over the library as a drawer on a wide window and as a dialog on a
    /// narrow one ([`SettingsPresentation::for_library`]).
    fn set_library_presentation(&mut self) {
        let (width, height) = self.screen;
        self.session
            .set_presentation(SettingsPresentation::for_library(
                width,
                height,
                self.session.settings().ui_scale,
            ));
    }

    /// The library screen's clock and its background work: a long press, the picker's answer, the
    /// import's progress and end.
    fn tick_launcher(&mut self, elapsed: Duration) {
        if let Mode::Launcher(scene) = &mut self.mode {
            let settings = self.session.settings();
            scene.set_ui_scale(settings.ui_scale);
            scene.set_theme(settings.theme_mode, self.system_light);
            scene.advance(elapsed);
        }
        self.poll_picker();
        self.poll_import();
        self.poll_remove();
        self.poll_patch_job();
        self.poll_created();
        self.poll_saves_plan();
        self.poll_saves_import();
        self.poll_saves_export();
        self.poll_soundfont();
    }

    /// Carries out what the player chose in the screen's dialogs.
    fn run_launcher_events(&mut self) {
        loop {
            let Mode::Launcher(scene) = &mut self.mode else {
                return;
            };
            let Some(event) = scene.take_event() else {
                return;
            };
            match event {
                LauncherEvent::Launch(index) => self.start_game(index),
                LauncherEvent::OpenDetails(index) => self.show_controls_for(index),
                LauncherEvent::PickFolder | LauncherEvent::PickFile => {
                    if let Some(picker) = &self.picker {
                        if event == LauncherEvent::PickFolder {
                            picker.pick_folder();
                        } else {
                            picker.pick_file();
                        }
                        self.awaiting_pick = Some(PickPurpose::Game);
                    } else {
                        scene.set_message(Some("Adding games is not possible here.".to_owned()));
                    }
                }
                LauncherEvent::CancelImport => {
                    if let Some(job) = &self.import {
                        job.cancel();
                    }
                    if let Some(job) = &self.patch_job {
                        job.cancel();
                    }
                    if let Some(job) = &self.soundfont_job {
                        job.cancel();
                    }
                    if let Some(job) = &self.saves_plan {
                        job.cancel();
                    }
                    if let Some(job) = &self.saves_import {
                        job.cancel();
                    }
                    if let Some(job) = &self.saves_export {
                        job.cancel();
                    }
                }
                LauncherEvent::Remove(index) => self.remove_game(index),
                LauncherEvent::InstallGame(index) => self.install_game(index),
                LauncherEvent::KeepArchive => self.pending_archive_cleanup = None,
                LauncherEvent::DeleteArchive => self.delete_archive(),
                LauncherEvent::OpenSettings => self.open_settings(),
                LauncherEvent::OpenGameSettings(index) => self.open_game_settings(index),
                LauncherEvent::AllowSharedFolder => self.allow_shared_folder(),
                LauncherEvent::SkipSharedFolder => self.remember_shared_folder_asked(),
                LauncherEvent::ChooseSoundFont => {
                    if let Some(picker) = &self.picker {
                        picker.pick_soundfont();
                        self.awaiting_pick = Some(PickPurpose::SoundFont);
                    } else {
                        scene.set_message(Some(
                            "Choosing a SoundFont is not possible here.".to_owned(),
                        ));
                    }
                }
                LauncherEvent::UseBuiltinSoundFont => self.use_builtin_soundfont(),
                LauncherEvent::OpenPatches(index) => self.open_patches(index),
                LauncherEvent::AddPatchFolder | LauncherEvent::AddPatchFile => {
                    if let Some(picker) = &self.picker {
                        if event == LauncherEvent::AddPatchFolder {
                            picker.pick_folder();
                        } else {
                            picker.pick_file();
                        }
                        self.awaiting_pick = Some(PickPurpose::Patch);
                    } else {
                        scene.set_message(Some("Adding patches is not possible here.".to_owned()));
                    }
                }
                LauncherEvent::TogglePatch(at) => self.change_patch(at, PatchChange::Toggle),
                LauncherEvent::MovePatchUp(at) => self.change_patch(at, PatchChange::Move(true)),
                LauncherEvent::MovePatchDown(at) => {
                    self.change_patch(at, PatchChange::Move(false));
                }
                LauncherEvent::RemovePatch(at) => self.change_patch(at, PatchChange::Remove),
                LauncherEvent::ResetPatches => self.reset_patches(),
                LauncherEvent::OpenSaves(index) => self.open_saves(index),
                LauncherEvent::ExportSaves => self.ask_saves_export(),
                LauncherEvent::ImportSavesFolder | LauncherEvent::ImportSavesFile => {
                    let folder = event == LauncherEvent::ImportSavesFolder;
                    self.ask_saves_import(folder);
                }
                LauncherEvent::ConfirmSavesImport => self.start_saves_import(),
                LauncherEvent::DeclineSavesImport => self.saves_pending = None,
                LauncherEvent::UndoSaves => self.undo_saves(),
                LauncherEvent::ToggleFavorite(at) => self.toggle_favorite(at),
                LauncherEvent::ChangeIcon => {
                    if let Some(picker) = &self.picker {
                        picker.pick_image();
                        self.awaiting_pick = Some(PickPurpose::Icon);
                    } else {
                        scene.set_message(Some(
                            "Choosing an image is not possible here.".to_owned(),
                        ));
                    }
                }
                LauncherEvent::SaveDetails(at) => self.save_details(at),
                LauncherEvent::ChangeSharedFolder => {
                    if let Some(picker) = &self.picker {
                        picker.pick_folder();
                        self.awaiting_pick = Some(PickPurpose::GamesFolder);
                    } else {
                        scene.set_message(Some(
                            "Choosing a folder is not possible here.".to_owned(),
                        ));
                    }
                }
                LauncherEvent::UseDefaultGamesFolder => self.use_games_dir(None),
            }
        }
    }

    /// Takes the picker's answer when it has come and starts what it was opened for: the import of
    /// a game, or the copy of a SoundFont.
    fn poll_picker(&mut self) {
        let Some(purpose) = self.awaiting_pick else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            self.awaiting_pick = None;
            return;
        };
        let Some(picked) = picker.take_picked() else {
            return;
        };
        self.awaiting_pick = None;
        match purpose {
            PickPurpose::Game => self.start_import(picker, picked),
            PickPurpose::SoundFont => self.start_soundfont(picker, picked),
            PickPurpose::Patch => self.start_patch_job(picker, picked),
            PickPurpose::SavesImport => self.start_saves_plan(picker, picked),
            PickPurpose::Icon => self.take_icon(&*picker, &picked),
            PickPurpose::GamesFolder => self.take_games_folder(&*picker, &picked),
        }
    }

    /// Keeps the games in the folder the player picked.
    fn take_games_folder(&mut self, picker: &dyn Picker, picked: &Picked) {
        match picked.kind {
            PickedKind::Cancelled => {}
            PickedKind::Error => self.say("The folder picker could not be opened."),
            PickedKind::Folder => {
                let external = picker.external_storage_path().unwrap_or_default();
                match crate::location::tree_uri_to_path(&picked.uri, &external) {
                    Some(dir) => self.use_games_dir(Some(dir)),
                    None => self.say(
                        "That folder cannot be used. Pick a folder in the phone's storage or on an SD card, not the storage itself.",
                    ),
                }
            }
            _ => self.say("Pick a folder."),
        }
    }

    /// Keeps the games in `dir` (`None`: the default folder), remembers the choice, makes the
    /// folder and lists the library again.
    fn use_games_dir(&mut self, dir: Option<PathBuf>) {
        let Some(library) = &mut self.library else {
            return;
        };
        if dir.is_some() && !library.can_choose_games_dir() {
            self.say(
                "Allow All files access first: the games folder is chosen in the shared folder.",
            );
            return;
        }
        if !library.set_custom_games_dir(dir.clone()) {
            self.say("The games folder cannot be changed here.");
            return;
        }
        library.prepare();
        let text = dir.as_ref().map(|dir| dir.to_string_lossy().into_owned());
        let saved = match &mut self.settings {
            Some(store) => store.set_shared_games_dir(text.clone()),
            None => Err("Settings cannot be kept on this device.".to_owned()),
        };
        self.setup_storage();
        self.refresh_games();
        match (saved, text) {
            (Err(message), _) => self.say(message),
            (Ok(()), Some(text)) => self.tell(format!("The games are kept in {text} now.")),
            (Ok(()), None) => self.tell("The games are kept in the default folder again."),
        }
    }

    /// Reads the image the player picked for the details sheet and shows it as the new icon.
    fn take_icon(&mut self, picker: &dyn Picker, picked: &Picked) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let outcome = match picked.kind {
            PickedKind::Cancelled => return,
            PickedKind::File => read_picked_image(picker, picked).and_then(|bytes| {
                if scene.set_details_icon(bytes) {
                    Ok(())
                } else {
                    Err("That file is not an image the library can show.".to_owned())
                }
            }),
            PickedKind::Error => Err("The file picker could not be opened.".to_owned()),
            _ => Err("Pick a .png, .jpg or .ico image.".to_owned()),
        };
        if let Err(message) = outcome {
            scene.set_message(Some(message));
        }
    }

    /// Stars game `index` of the list, or takes its star away.
    fn toggle_favorite(&mut self, index: usize) {
        let Some(slug) = self
            .scene()
            .and_then(|scene| scene.games().get(index))
            .map(|game| game.slug.clone())
        else {
            return;
        };
        let Some(store) = &mut self.settings else {
            self.say("Favorites cannot be kept on this device.");
            return;
        };
        let result = store.toggle_favorite(&slug);
        self.sync_favorites();
        if let Err(message) = result {
            log::warn!("{message}");
            self.say(&message);
        }
    }

    /// Marks the games the player starred on the library screen.
    fn sync_favorites(&mut self) {
        let Some(store) = &self.settings else {
            return;
        };
        let favorites = store.settings().favorites.clone();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_favorites(&favorites);
        }
    }

    /// Keeps the details the sheet of game `index` holds and lists the library again.
    fn save_details(&mut self, index: usize) {
        let Some((game, form)) = self
            .scene()
            .and_then(|scene| Some((scene.games().get(index)?.clone(), scene.details_form())))
        else {
            return;
        };
        let Some(library) = &mut self.library else {
            return;
        };
        let saved = library.save_details(&game, &form);
        self.refresh_games();
        if let Err(message) = saved {
            self.say(&message);
        }
    }

    /// The store of patches and the game whose patches the screen shows; `None` when the library
    /// keeps none or another screen shows.
    fn patch_target(&self) -> Option<(PatchStore, wolf_host::sideload::GameDescriptor)> {
        let Mode::Launcher(scene) = &self.mode else {
            return None;
        };
        let game = scene.games().get(scene.patches_game()?)?.clone();
        Some((self.library.as_ref()?.patches()?.clone(), game))
    }

    /// Tells the screen whether the library keeps patches and which games have one on.
    fn sync_patches(&mut self) {
        let store = self
            .library
            .as_ref()
            .and_then(|library| library.patches())
            .cloned();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.set_patches_available(store.is_some());
        let counts = scene
            .games()
            .iter()
            .map(|game| {
                store.as_ref().map_or(0, |store| {
                    u32::try_from(store.enabled_count(&game.slug)).unwrap_or(u32::MAX)
                })
            })
            .collect();
        scene.set_patch_counts(counts);
    }

    /// Shows the patches of game `index` of the list.
    fn open_patches(&mut self, index: usize) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(store) = self.library.as_ref().and_then(|library| library.patches()) else {
            return;
        };
        let Some(game) = scene.games().get(index) else {
            return;
        };
        scene.show_patches(index, patch_rows(store, &game.slug));
    }

    /// Shows the patch rows again, and the cards' markers, as the patches changed.
    fn refresh_patches(&mut self) {
        if let Some((store, game)) = self.patch_target()
            && let Mode::Launcher(scene) = &mut self.mode
        {
            scene.set_patch_rows(patch_rows(&store, &game.slug));
        }
        self.sync_patches();
    }

    /// Carries out `change` on patch `at` of the screen.
    fn change_patch(&mut self, at: usize, change: PatchChange) {
        let Some((store, game)) = self.patch_target() else {
            return;
        };
        let Some(entry) = store.list(&game.slug).into_iter().nth(at) else {
            self.refresh_patches();
            return;
        };
        let done = match change {
            PatchChange::Toggle => store.set_enabled(&game.slug, &entry.id, !entry.enabled),
            PatchChange::Move(up) => store.move_patch(&game.slug, &entry.id, up),
            PatchChange::Remove => store.remove(&game.slug, &entry.id),
        };
        self.refresh_patches();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match (done, change) {
            (Err(error), _) => {
                scene.set_message(Some(format!("The patch could not be changed: {error}")));
            }
            (Ok(()), PatchChange::Remove) => {
                scene.set_notice(format!("Removed patch {}.", entry.name));
            }
            (Ok(()), _) => {}
        }
    }

    /// Turns every patch of the game off.
    fn reset_patches(&mut self) {
        let Some((store, game)) = self.patch_target() else {
            return;
        };
        let done = store.reset(&game.slug);
        self.refresh_patches();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match done {
            Ok(_) => scene.set_notice(format!(
                "{} is back to its original files. The patches are kept.",
                game.title
            )),
            Err(error) => {
                scene.set_message(Some(format!("The patches could not be reset: {error}")))
            }
        }
    }

    /// Starts copying what `picked` is as a patch of the game the screen shows.
    fn start_patch_job(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        if picked.kind == PickedKind::Cancelled {
            return;
        }
        let target = self.patch_target();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some((store, game)) = target else {
            scene.set_message(Some("The app cannot keep patches here.".to_owned()));
            return;
        };
        match patch_name_for(&picked) {
            Err(why) => scene.set_message(Some(why)),
            Ok(name) => {
                let job = PatchJob::start(picker, picked, store, game.slug, name);
                scene.show_import(job.name());
                self.patch_job = Some(job);
            }
        }
    }

    /// Follows the patch import: the progress bar, then its end, which shows the patches again.
    fn poll_patch_job(&mut self) {
        let Some(job) = &mut self.patch_job else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            return;
        };
        self.patch_job = None;
        self.refresh_patches();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(added) => scene.set_notice(added.summary()),
            Err(PatchError::Cancelled) => {
                scene.set_notice("Adding the patch was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    // ----- saves -----

    /// Shows `message` at the bottom of the library as an error.
    fn say(&mut self, message: impl Into<String>) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_message(Some(message.into()));
        }
    }

    /// Shows `message` at the bottom of the library as good news.
    fn tell(&mut self, message: impl Into<String>) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_notice(message.into());
        }
    }

    /// Tells the screen whether the library keeps saves it can export and import.
    fn sync_saves(&mut self) {
        let kept = self
            .library
            .as_ref()
            .is_some_and(|library| library.saves().is_some());
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_saves_available(kept);
        }
    }

    /// The store of saves and the game whose saves the screen shows; `None` when the library
    /// keeps none or another screen shows.
    fn saves_target(&self) -> Option<(SaveStore, wolf_host::sideload::GameDescriptor)> {
        let Mode::Launcher(scene) = &self.mode else {
            return None;
        };
        let game = scene.games().get(scene.saves_game()?)?.clone();
        Some((self.library.as_ref()?.saves()?, game))
    }

    /// How far the device's local time is from UTC at `unix`, in seconds east.
    fn utc_offset(&self, unix: i64) -> i32 {
        self.picker
            .as_ref()
            .map_or(0, |picker| picker.utc_offset_seconds(unix))
    }

    /// What the Saves screen of `slug` shows.
    fn saves_view(&self, store: &SaveStore, slug: &str) -> SavesView {
        let offset = self.utc_offset(unix_now());
        SavesView {
            summary: store.summary(slug).text(offset),
            can_undo: store.has_backup(slug),
        }
    }

    /// Shows the Saves screen of game `index` of the list.
    fn open_saves(&mut self, index: usize) {
        let Some(store) = self.library.as_ref().and_then(|library| library.saves()) else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let Mode::Launcher(scene) = &self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index) else {
            return;
        };
        let view = self.saves_view(&store, &game.slug);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_saves(index, view);
        }
    }

    /// Shows the summary and the Undo row again, as the saves changed.
    fn refresh_saves(&mut self) {
        if let Some((store, game)) = self.saves_target() {
            let view = self.saves_view(&store, &game.slug);
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.set_saves_view(view);
            }
        }
    }

    /// Opens the save-to dialog for an export of the saves the screen shows.
    fn ask_saves_export(&mut self) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let Some(picker) = self.picker.clone() else {
            self.say("Exporting saves is not possible here.");
            return;
        };
        if store.summary(&game.slug).files == 0 {
            self.say(SaveError::NothingToExport.to_string());
            return;
        }
        let now = unix_now();
        let day = Civil::from_unix(now, picker.utc_offset_seconds(now)).compact_date();
        picker.create_zip(&export_file_name(&game.slug, &day));
        self.awaiting_create = Some(game.slug);
    }

    /// Takes the save-to dialog's answer when it has come: a document to write the export to. A
    /// dialog the player backed out of changes nothing and says nothing.
    fn poll_created(&mut self) {
        let Some(slug) = self.awaiting_create.clone() else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            self.awaiting_create = None;
            return;
        };
        let Some(created) = picker.take_created() else {
            return;
        };
        self.awaiting_create = None;
        match created.kind {
            PickedKind::Cancelled => {}
            PickedKind::File => self.start_saves_export(picker, created, &slug),
            _ => self.say("The file to export to could not be created."),
        }
    }

    /// Starts writing the saves of game `slug` into the document `created`.
    fn start_saves_export(&mut self, picker: Arc<dyn Picker>, created: Picked, slug: &str) {
        let target = self.saves_target();
        let Some((store, game)) = target.filter(|(_, game)| game.slug == slug) else {
            self.say("The saves to export are no longer on the screen.");
            return;
        };
        let now = unix_now();
        let date = Civil::from_unix(now, picker.utc_offset_seconds(now)).date();
        let details = ExportDetails {
            slug: game.slug,
            title: game.title,
            date,
            engine: env!("CARGO_PKG_VERSION").to_owned(),
            now,
        };
        let name = if created.name.is_empty() {
            "the file".to_owned()
        } else {
            created.name.clone()
        };
        let job = SavesExportJob::start(picker, created, store, details, name);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_task("Exporting saves".to_owned());
        }
        self.saves_export = Some(job);
    }

    /// Follows the export: the progress bar, then its end.
    fn poll_saves_export(&mut self) {
        let Some(job) = &mut self.saves_export else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            return;
        };
        self.saves_export = None;
        self.refresh_saves();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(done) => scene.set_notice(format!("Saves exported ({}).", files_text(done.files))),
            Err(SaveError::Cancelled) => {
                scene.set_notice("Exporting the saves was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Opens the picker on saves to restore into the game the screen shows.
    fn ask_saves_import(&mut self, folder: bool) {
        if self.saves_target().is_none() {
            self.say("The app cannot keep saves here.");
            return;
        }
        let Some(picker) = &self.picker else {
            self.say("Importing saves is not possible here.");
            return;
        };
        if folder {
            picker.pick_folder();
        } else {
            picker.pick_file();
        }
        self.awaiting_pick = Some(PickPurpose::SavesImport);
    }

    /// Starts reading what `picked` holds, to ask whether to replace the saves with it.
    fn start_saves_plan(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        if picked.kind == PickedKind::Cancelled {
            return;
        }
        let name = match saves_pick_name(&picked) {
            Ok(name) => name,
            Err(why) => {
                self.say(why);
                return;
            }
        };
        let Some((_, game)) = self.saves_target() else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let job = SavesPlanJob::start(picker, picked.clone(), name.clone());
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_task(format!("Reading {name}"));
        }
        self.saves_pending = Some(PendingSaves {
            picked,
            name,
            slug: game.slug,
        });
        self.saves_plan = Some(job);
    }

    /// Follows the reading of the pick; at its end the player is asked, or told what is wrong.
    fn poll_saves_plan(&mut self) {
        let Some(job) = &mut self.saves_plan else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            return;
        };
        self.saves_plan = None;
        let name = self
            .saves_pending
            .as_ref()
            .map(|pending| pending.name.clone());
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match (outcome, name) {
            (Ok(files), Some(name)) => scene.ask_import_saves(files, &name),
            (Err(SaveError::Cancelled), _) => {
                self.saves_pending = None;
                scene.set_notice("Nothing was changed.".to_owned());
            }
            (Err(error), _) => {
                self.saves_pending = None;
                scene.set_message(Some(error.to_string()));
            }
            (Ok(_), None) => {}
        }
    }

    /// The player confirmed: restores the pick, keeping the current saves as a backup.
    fn start_saves_import(&mut self) {
        let Some(pending) = self.saves_pending.take() else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let target = self.saves_target();
        let Some((store, game)) = target.filter(|(_, game)| game.slug == pending.slug) else {
            self.say("The saves to replace are no longer on the screen.");
            return;
        };
        let job = SavesImportJob::start(picker, pending.picked, store, game.slug, pending.name);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_task("Restoring saves".to_owned());
        }
        self.saves_import = Some(job);
    }

    /// Follows the restoring of the saves: the progress bar, then its end.
    fn poll_saves_import(&mut self) {
        let Some(job) = &mut self.saves_import else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            return;
        };
        self.saves_import = None;
        self.refresh_saves();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(done) => scene.set_notice(done.summary()),
            Err(SaveError::Cancelled) => scene
                .set_notice("Restoring the saves was cancelled. Nothing was changed.".to_owned()),
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Brings back the saves the last import replaced.
    fn undo_saves(&mut self) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let outcome = store.undo(&game.slug);
        self.refresh_saves();
        match outcome {
            Ok(files) => self.tell(format!(
                "Your previous saves are back ({}).",
                files_text(files)
            )),
            Err(error) => self.say(error.to_string()),
        }
    }

    /// The rows of the settings screen, as the settings and the library's shared folder are now;
    /// `None` when the app keeps no settings. The shared folder's row is there only where the
    /// build has one.
    fn settings_rows(&self) -> Option<Vec<crate::launcher_scene::SettingsRow>> {
        let mut rows = self.settings.as_ref().map(SettingsStore::rows)?;
        let shared = self.library.as_ref().map(|library| library.shared_folder());
        rows.extend(shared.as_ref().and_then(shared_folder_row));
        if self
            .library
            .as_ref()
            .is_some_and(|library| library.can_choose_games_dir())
        {
            let chosen = self
                .settings
                .as_ref()
                .and_then(|store| store.settings().shared_games_dir.clone());
            rows.extend(games_folder_rows(chosen));
        }
        Some(rows)
    }

    /// Tells the library screen where the games are kept, in words, and which folder is the
    /// player's own shared one: the empty hint, the Add game dialog and the question before
    /// removing a game say so.
    fn sync_location(&mut self) {
        let Some(library) = &self.library else {
            return;
        };
        let (home, shared) = match library.shared_folder() {
            SharedFolderState::On(games) => (library.describe_location(), Some(games)),
            _ => (None, None),
        };
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_home(home);
            scene.set_shared_games_dir(shared);
        }
    }

    /// Looks at the library's shared folder again; true when it is not as it was (All files
    /// access was allowed or revoked meanwhile). The library then makes its folders; nothing is
    /// moved or deleted. The caller lists the games again.
    fn sync_shared_folder(&mut self) -> bool {
        let Some(library) = &self.library else {
            return false;
        };
        let state = library.shared_folder();
        if state == self.shared_state {
            return false;
        }
        log::info!("shared folder: {:?} -> {state:?}", self.shared_state);
        self.shared_state = state;
        library.prepare();
        true
    }

    /// Opens the system's All files access page; the answer is read when the app is back.
    fn allow_shared_folder(&mut self) {
        match &self.picker {
            Some(picker) => picker.open_all_files_settings(),
            None => self.say("The system's settings cannot be opened from here."),
        }
        // Whatever the player does there, the question was answered.
        self.remember_shared_folder_asked();
    }

    /// Writes down that the question about the shared folder was asked, so that it is not asked
    /// again. A failure to write is logged: the question is then asked at the next start.
    fn remember_shared_folder_asked(&mut self) {
        let Some(store) = &mut self.settings else {
            return;
        };
        if let Err(e) = store.set_shared_folder_asked() {
            log::error!("{e}");
        }
    }

    /// Asks once, in a dialog, whether the games may live in the shared folder: only where the
    /// library has one that is off, the settings can remember the answer and the player was not
    /// asked before. Either answer is remembered; the Settings screen keeps the row.
    pub fn offer_shared_folder(&mut self) {
        let (Some(library), Some(store)) = (&self.library, &self.settings) else {
            return;
        };
        if store.shared_folder_asked() {
            return;
        }
        let SharedFolderState::Off(games) = library.shared_folder() else {
            return;
        };
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.ask_shared_folder(&games);
        }
    }

    /// Opens the settings modal over the library, the one the game has.
    fn open_settings(&mut self) {
        if self.settings.is_none() {
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.set_message(Some("Settings cannot be kept on this device.".to_owned()));
            }
            return;
        }
        let was_open = self.session.is_open();
        if !was_open {
            // The gear of the library edits the settings every game follows.
            self.game_scope = None;
            self.session.set_context(SettingsContext::System, false);
            self.adopt_stored_settings();
            self.set_library_presentation();
            self.session.toggle();
        }
        self.settings_touched(was_open);
    }

    /// Opens the settings modal over the library on the overrides of game `index`: its header
    /// names the game, and what the player changes is kept for that game alone.
    fn open_game_settings(&mut self, index: usize) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index).cloned() else {
            return;
        };
        let file = self
            .library
            .as_ref()
            .and_then(|library| library.settings_file(&game));
        let (Some(file), Some(_)) = (file, &self.settings) else {
            scene.set_message(Some(
                "Settings cannot be kept for a game on this device.".to_owned(),
            ));
            return;
        };
        if self.session.is_open() {
            return;
        }
        self.game_scope = Some(GameScope {
            title: game.title.clone(),
            slug: game.slug.clone(),
            file,
        });
        self.session.set_context(
            SettingsContext::Game {
                title: game.title,
                game_id: game.slug,
            },
            false,
        );
        self.adopt_stored_settings();
        self.set_library_presentation();
        self.session.toggle();
        self.settings_touched(false);
    }

    /// Gives the library screen the options the settings modal does not hold (the SoundFont file,
    /// the shared folder), as the settings are now.
    fn refresh_settings(&mut self) {
        let options = self
            .settings_rows()
            .map(|rows| OptionRow::from_rows(&rows))
            .unwrap_or_default();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_options(options);
        }
    }

    /// Checks and copies the SoundFont `picked`, as the setting to be.
    fn start_soundfont(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match picked.kind {
            PickedKind::Cancelled => return,
            PickedKind::Error => {
                scene.set_message(Some("The file picker could not be opened.".to_owned()));
                return;
            }
            PickedKind::File if is_soundfont_name(&picked.name) => {}
            _ => {
                scene.set_message(Some("Pick a .sf2 SoundFont file.".to_owned()));
                return;
            }
        }
        let Some(store) = &self.settings else {
            scene.set_message(Some("Settings cannot be kept on this device.".to_owned()));
            return;
        };
        let job = SoundFontJob::start(
            picker,
            picked,
            store.soundfonts_dir().to_path_buf(),
            store.file().to_path_buf(),
            store.settings().clone(),
        );
        scene.show_import(job.name());
        self.soundfont_job = Some(job);
    }

    /// Follows the SoundFont copy: the progress bar, then its end.
    fn poll_soundfont(&mut self) {
        let Some(job) = &mut self.soundfont_job else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            return;
        };
        self.soundfont_job = None;
        let chosen = match &outcome {
            Ok(settings) => {
                if let Some(store) = &mut self.settings {
                    store.set(settings.clone());
                }
                self.settings
                    .as_ref()
                    .and_then(SettingsStore::chosen_soundfont)
                    .map(|chosen| chosen.name)
            }
            Err(_) => None,
        };
        self.refresh_settings();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(_) => {
                scene.set_notice(format!("Soundfont set to {}", chosen.unwrap_or_default()));
            }
            Err(SoundFontError::Cancelled) => {
                scene.set_notice("Adding the SoundFont was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Goes back to the SoundFont the app carries.
    fn use_builtin_soundfont(&mut self) {
        let result = match &mut self.settings {
            Some(store) => store.use_builtin(),
            None => Err("Settings cannot be kept on this device.".to_owned()),
        };
        self.refresh_settings();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match result {
            Ok(()) => scene.set_notice("Using the built-in SoundFont.".to_owned()),
            Err(why) => scene.set_message(Some(why)),
        }
    }

    fn start_import(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        self.pending_archive_cleanup = None;
        self.begin_import(picker, picked);
    }

    /// Unpacks the hand-placed `.7z` / `.rar` card `index` of the list into the library, with the
    /// progress bar of any import. When it is done the player is asked whether to delete the
    /// archive ([`MobileApp::poll_import`]).
    fn install_game(&mut self, index: usize) {
        if self.import.is_some() {
            return;
        }
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index).cloned() else {
            return;
        };
        if !game.is_installable {
            return;
        }
        let Some(picker) = self.picker.clone() else {
            scene.set_message(Some("Installing games is not possible here.".to_owned()));
            return;
        };
        let name = game
            .source_path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let picked = Picked {
            kind: PickedKind::File,
            uri: game.source_path.to_string_lossy().into_owned(),
            name,
        };
        self.pending_archive_cleanup = None;
        if self.begin_import(picker, picked) {
            self.pending_archive_cleanup = Some(game.source_path);
        }
    }

    /// Deletes the archive the player was asked about, through the library, which refuses
    /// anything but a `.7z` / `.rar` file in its games folder; the unpacked game stays.
    fn delete_archive(&mut self) {
        let Some(archive) = self.pending_archive_cleanup.take() else {
            return;
        };
        let result = match &mut self.library {
            Some(library) => library.delete_archive_file(&archive),
            None => Err("This archive cannot be deleted.".to_owned()),
        };
        self.refresh_games();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match result {
            Ok(()) => scene.set_notice("Deleted the original archive.".to_owned()),
            Err(why) => scene.set_message(Some(why)),
        }
    }

    /// Starts the import of `picked`; whether it started.
    fn begin_import(&mut self, picker: Arc<dyn Picker>, picked: Picked) -> bool {
        let dest = self
            .library
            .as_ref()
            .and_then(|library| library.import_dir());
        let Mode::Launcher(scene) = &mut self.mode else {
            return false;
        };
        if picked.kind == PickedKind::Cancelled {
            return false;
        }
        let Some(dest) = dest else {
            scene.set_message(Some("The app has no folder to keep games in.".to_owned()));
            return false;
        };
        match plan_for(&picked, &dest) {
            Err(why) => {
                scene.set_message(Some(why));
                false
            }
            Ok(plan) => {
                let job = ImportJob::start(picker.clone(), picked, dest, plan);
                scene.show_import(job.name());
                let title = format!("Importing {}...", job.name());
                self.import = Some(job);
                self.import_notice.reset();
                picker.ensure_notification_permission();
                picker.show_job_notification(
                    NOTIFICATION_IMPORT,
                    &title,
                    "Starting...",
                    0,
                    0,
                    true,
                );
                self.sync_wake_lock();
                true
            }
        }
    }

    /// Follows the import: the progress bar, then its end, which rescans the library.
    fn poll_import(&mut self) {
        let Some(job) = &mut self.import else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        let name = job.name().to_owned();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            let status = import_status(&progress);
            if self.import_notice.allows(Instant::now(), &status)
                && let Some(picker) = &self.picker
            {
                let max = if progress.bytes_total > 0 || progress.files_total > 0 {
                    100
                } else {
                    0
                };
                let percent = percent_of(&progress, true);
                picker.show_job_notification(
                    NOTIFICATION_IMPORT,
                    &format!("Importing {name}..."),
                    &status,
                    percent,
                    max,
                    true,
                );
            }
            return;
        };
        self.import = None;
        self.sync_wake_lock();
        if let Some(library) = &self.library {
            library.hide_from_media_scanner();
        }
        self.refresh_games();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        let archive = self.pending_archive_cleanup.take();
        // Dismissible, whatever came of it; a cancelled import leaves a note too.
        let (done_title, done_status) = match &outcome {
            Ok(path) => {
                let added = scene
                    .games()
                    .iter()
                    .find(|game| game.source_path == *path)
                    .map_or_else(|| name.clone(), |game| game.title.clone());
                ("Import complete".to_owned(), format!("Added {added}"))
            }
            Err(ImportError::Cancelled) => (
                "Import cancelled".to_owned(),
                format!("{name} import cancelled"),
            ),
            Err(error) => ("Import failed".to_owned(), error.to_string()),
        };
        if let Some(picker) = &self.picker {
            picker.show_job_notification(
                NOTIFICATION_IMPORT,
                &done_title,
                &done_status,
                0,
                0,
                false,
            );
        }
        match outcome {
            Ok(path) => {
                let title = scene
                    .games()
                    .iter()
                    .find(|game| game.source_path == path)
                    .map(|game| game.title.clone())
                    .or_else(|| {
                        path.file_stem()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                    .unwrap_or_default();
                scene.set_notice(format!("Added {title}"));
                // A game unpacked from an archive the player put in the library by hand: the
                // archive is only taking room now, so the player is asked.
                if let Some(archive) = archive {
                    scene.ask_delete_archive(&title, &archive);
                    self.pending_archive_cleanup = Some(archive);
                }
            }
            Err(ImportError::Cancelled) => {
                scene.set_notice("Adding the game was cancelled.".to_owned())
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Deletes game `index` of the list from the library; its saves stay. A library that can
    /// delete in the background does so with a progress bar and no Cancel button; the others
    /// delete before the call returns.
    fn remove_game(&mut self, index: usize) {
        if self.remove_job.is_some() {
            return;
        }
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let (Some(game), Some(library)) = (scene.games().get(index).cloned(), &mut self.library)
        else {
            return;
        };
        match library.removal(&game) {
            Some(Ok(job)) => {
                scene.show_removal(job.name());
                let title = format!("Removing {}...", job.name());
                self.remove_job = Some(job);
                self.remove_notice.reset();
                if let Some(picker) = &self.picker {
                    picker.ensure_notification_permission();
                    picker.show_job_notification(
                        NOTIFICATION_REMOVE,
                        &title,
                        "Starting...",
                        0,
                        0,
                        true,
                    );
                }
                self.sync_wake_lock();
            }
            Some(Err(why)) => scene.set_message(Some(why)),
            None => {
                let removed = library.remove(&game);
                self.finish_removal(&game.title, removed);
            }
        }
    }

    /// Holds the wake lock while an import or a removal runs and lets it go when the last one
    /// ends, so that a copy goes on with the screen off.
    fn sync_wake_lock(&mut self) {
        let wanted = self.import.is_some() || self.remove_job.is_some();
        if wanted == self.wake_lock_held {
            return;
        }
        self.wake_lock_held = wanted;
        if let Some(picker) = &self.picker {
            if wanted {
                picker.acquire_wake_lock();
            } else {
                picker.release_wake_lock();
            }
        }
    }

    /// What the loop does with no window (the app is in the background): follows a running import
    /// or removal, so that its notification moves and its end is noticed, and wakes again soon
    /// while one runs. Otherwise it waits for the window to come back.
    fn background_flow(&mut self) -> ControlFlow {
        if self.import.is_some() || self.remove_job.is_some() {
            self.poll_import();
            self.poll_remove();
        }
        if self.import.is_some() || self.remove_job.is_some() {
            ControlFlow::WaitUntil(Instant::now() + BACKGROUND_POLL)
        } else {
            ControlFlow::Wait
        }
    }

    /// Follows the removal: the progress bar, then its end, which rescans the library.
    fn poll_remove(&mut self) {
        let Some(job) = &mut self.remove_job else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        let title = job.name().to_owned();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            let status = removal_status(&progress);
            if self.remove_notice.allows(Instant::now(), &status)
                && let Some(picker) = &self.picker
            {
                let max = if progress.files_total > 0 { 100 } else { 0 };
                picker.show_job_notification(
                    NOTIFICATION_REMOVE,
                    &format!("Removing {title}..."),
                    &status,
                    percent_of(&progress, false),
                    max,
                    true,
                );
            }
            return;
        };
        self.remove_job = None;
        self.sync_wake_lock();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.end_import();
        }
        if let Some(picker) = &self.picker {
            let (done_title, done_status) = match &outcome {
                Ok(()) => (
                    "Removal complete".to_owned(),
                    format!("Removed {title}. Saves preserved."),
                ),
                Err(why) => ("Removal failed".to_owned(), why.clone()),
            };
            picker.show_job_notification(
                NOTIFICATION_REMOVE,
                &done_title,
                &done_status,
                0,
                0,
                false,
            );
        }
        self.finish_removal(&title, outcome);
    }

    /// Lists the library again after the removal of `title` and says how it went.
    fn finish_removal(&mut self, title: &str, removed: Result<(), String>) {
        self.refresh_games();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match removed {
            Ok(()) => scene.set_notice(format!("Removed {title}. Its saves are kept.")),
            Err(why) => scene.set_message(Some(why)),
        }
    }

    /// Lists the library again.
    fn refresh_games(&mut self) {
        let (Some(library), Mode::Launcher(_)) = (&mut self.library, &self.mode) else {
            return;
        };
        let games = library.scan();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_games(games);
        }
        self.sync_favorites();
        self.sync_patches();
        self.sync_saves();
        self.sync_location();
        self.refresh_settings();
    }

    fn request_redraw(&self) {
        if let Some(presenter) = &self.presenter {
            presenter.window.request_redraw();
        }
    }

    /// Lets go of every finger and key held: their lifts will not come, or
    /// belong to what was on screen before.
    fn release_touches(&mut self) {
        self.tracker.release_all();
        self.pointer.release_all();
        self.hardware_keys.release_all();
        self.stick_steps.release();
        self.touch_positions.clear();
        self.game_fingers.clear();
        self.long_press_ticks = 0;
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.release();
        }
    }

    /// Pauses `audio` on `Suspended` and resumes it on `Resumed`.
    pub fn set_audio_control(&mut self, audio: AudioControl) {
        self.audio = audio;
    }

    pub fn host(&self) -> &EngineHost {
        &self.host
    }

    pub fn tracker(&self) -> &TouchTracker {
        &self.tracker
    }

    /// True while the window and its surface exist.
    pub fn is_presenting(&self) -> bool {
        self.presenter.is_some()
    }

    /// A touch event: fingers landing, sliding and lifting. A cancelled touch
    /// (the system took it over) is a lift. While the input box is open, the
    /// Confirm and Cancel buttons submit and cancel it, so hiding the soft
    /// keyboard never leaves the player stuck; other touches do nothing.
    pub fn on_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        // The left stick of a controller is not a finger.
        if let Some((stick_x, stick_y)) =
            stick_event(self.touch_positions.get(&id).copied(), phase, x, y)
        {
            self.on_stick(stick_x, stick_y);
            return;
        }
        match phase {
            TouchPhase::Started | TouchPhase::Moved => {
                self.touch_positions.insert(id, (x, y));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.touch_positions.remove(&id);
            }
        }
        if matches!(self.mode, Mode::Launcher(_)) {
            // A finger on the screen takes the keyboard's and the controller's hints down.
            if let (TouchPhase::Started, Mode::Launcher(scene)) = (phase, &mut self.mode) {
                scene.set_input_hint_mode(InputHintMode::Touch);
            }
            // The settings modal covers the library while it is open; its fingers are its own.
            if (self.session.is_open() || self.modal_fingers.contains(&id))
                && self.settings_touch(id, phase, x, y)
            {
                return;
            }
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.on_touch(id, phase, x, y);
            }
            self.run_launcher_events();
            return;
        }
        if self.host.text_entry.is_some() {
            if phase == TouchPhase::Started {
                match self.tracker.layout().classify(x, y) {
                    TouchControl::Confirm => self.host.text_entry_key(EntryKey::Submit),
                    TouchControl::Cancel => self.host.text_entry_key(EntryKey::Cancel),
                    _ => {}
                }
            }
            return;
        }
        // The modal covers the panel; a finger that lands on the open panel is its own.
        if !self.session.is_open()
            && ((phase == TouchPhase::Started && self.host.hud.is_open())
                || self.panel_fingers.contains_key(&id))
        {
            self.panel_touch(id, phase, x, y);
            return;
        }
        if self.settings_touch(id, phase, x, y) {
            return;
        }
        match phase {
            TouchPhase::Started => {
                self.feed_pointer_scale();
                // Only a finger that lands on the game drives the mouse; one
                // that lands on a control of the gamepad holds that control.
                if self.tracker.layout().classify(x, y) == TouchControl::GameArea {
                    let at = self.map_point(x, y);
                    self.pointer.touch_start(id, at);
                    // Touching a choice row highlights it at once.
                    self.host.assist_drag(&mut self.pointer);
                    self.game_fingers.insert(id);
                }
                self.tracker.press(id, x, y);
                // Three fingers are the HUD gesture, not a click: the one that
                // already drove the mouse lets go.
                if self.tracker.is_hud_gesture() {
                    self.pointer.release_all();
                }
            }
            TouchPhase::Moved => {
                self.feed_pointer_scale();
                let at = self.map_point(x, y);
                self.pointer.touch_move(id, at);
                // A drag on a script screen waiting for the keys moves the selection with the
                // finger, or presses directions; anywhere else it is dropped.
                self.host.assist_drag(&mut self.pointer);
                self.tracker.moved(id, x, y);
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if phase == TouchPhase::Cancelled {
                    self.pointer.touch_cancel(id);
                } else {
                    self.pointer.touch_end(id);
                }
                // The drag is over: the selection stays where the finger left it.
                self.host.assist_drag(&mut self.pointer);
                self.tracker.release(id);
                self.game_fingers.remove(&id);
                // Three fingers tapped together: the developer HUD's next tab.
                if self.tracker.take_hud_tap() {
                    self.host.hud.cycle();
                    self.pointer.release_all();
                }
                // A tap while a message is shown or on a choice row, or two
                // fingers, for a game whose windows ignore the mouse.
                if let Some(tap) = self.pointer.take_tap() {
                    self.host.assist_tap(tap);
                }
            }
        }
    }

    /// The left stick of a controller is at `(x, y)`. In the game it walks the hero like the
    /// D-pad does; on the library and in the settings drawer it steps the focus, then again
    /// while it is held.
    fn on_stick(&mut self, x: f64, y: f64) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_input_hint_mode(InputHintMode::Controller);
        }
        if self.stick_navigates() {
            let now = self.now_ms();
            if let Some(direction) = self.stick_steps.set(x, y, now) {
                self.step_with_stick(direction);
            }
            return;
        }
        self.stick_steps.release();
        if self.host.text_entry.is_none() && !self.host.hud.is_open() {
            self.hardware_keys.set_stick(x, y);
        }
    }

    /// Whether the stick steps a focus (the library, the settings drawer) and does not walk.
    fn stick_navigates(&self) -> bool {
        matches!(self.mode, Mode::Launcher(_)) || self.session.is_open()
    }

    /// Milliseconds since the app began.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Takes the steps a held stick is due, as the clock goes on.
    fn repeat_stick(&mut self) {
        if !self.stick_navigates() {
            return;
        }
        let now = self.now_ms();
        if let Some(direction) = self.stick_steps.repeat(now) {
            self.step_with_stick(direction);
        }
    }

    /// One step of the focus toward `direction`.
    fn step_with_stick(&mut self, direction: StickDirection) {
        if self.session.is_open() {
            let was_open = true;
            let nav = match direction {
                StickDirection::Up => SettingsNav::Up,
                StickDirection::Down => SettingsNav::Down,
                StickDirection::Left => SettingsNav::Left,
                StickDirection::Right => SettingsNav::Right,
            };
            self.session.nav(nav);
            self.settings_touched(was_open);
        } else if let Mode::Launcher(scene) = &mut self.mode {
            let (dx, dy) = match direction {
                StickDirection::Up => (0, -1),
                StickDirection::Down => (0, 1),
                StickDirection::Left => (-1, 0),
                StickDirection::Right => (1, 0),
            };
            scene.move_focus(dx, dy);
        }
    }

    /// Tells the pointer how big a millimetre is in window pixels and where the game is drawn, so
    /// a swipe step is the same distance on every phone and at every game resolution. winit's
    /// scale factor on Android is the display's density over 160 (a dp is 1/160 inch), which is
    /// where the pixels per millimetre come from; before a window exists the pointer keeps its
    /// default (a 96 dpi screen).
    fn feed_pointer_scale(&mut self) {
        let viewport = self.game_viewport();
        self.pointer
            .set_view(&viewport.rect(), self.host.scene_size());
        if let Some(presenter) = &self.presenter {
            #[allow(clippy::cast_possible_truncation)]
            let per_mm = (presenter.window.scale_factor() * DP_PER_INCH / MM_PER_INCH) as f32;
            self.pointer.set_pixels_per_mm(per_mm);
        }
    }

    /// A screen position on the game's screen, through the viewport the
    /// surface is presented in (the margins around it are not the game).
    fn map_point(&self, x: f64, y: f64) -> Option<MappedPoint> {
        self.game_viewport().rect().map_extended(
            (x, y),
            self.host.scene_size(),
            self.host.resolution(),
        )
    }

    /// Where the frame shown ([`EngineHost::shown_frame`]: the game's, or the wider map "Extend
    /// Map" draws around it) is drawn on the screen.
    fn game_viewport(&self) -> Viewport {
        let frame = self.host.shown_frame();
        let settings = self.session.settings();
        Viewport::for_mode(
            settings.scale_mode,
            settings.portrait_position,
            frame.width,
            frame.height,
            self.screen.0,
            self.screen.1,
        )
    }

    /// Gives the host the shape of the screen when "Extend Map" is on, so it draws the map out
    /// to the screen's edges; none otherwise or before the screen has a size.
    fn sync_extend_aspect(&mut self) {
        let (width, height) = self.screen;
        let aspect = (self.session.settings().extend_map && width > 0 && height > 0)
            .then(|| width as f32 / height as f32);
        self.host.set_extend_aspect(aspect);
    }

    /// The screen changed size: the controls are laid out again. A resize to the size already
    /// shown is ignored: hiding the system bars makes the system send one, which would hide them
    /// again for good and drop the finger of a tap in progress. A surface created for the same
    /// size (after `Resumed`) is not bound to it yet, so that still goes through.
    fn on_resize(&mut self, size: PhysicalSize<u32>) {
        let bound = self.presenter.as_ref().is_none_or(|p| p.size == size);
        if (size.width, size.height) == self.screen && bound {
            return;
        }
        self.reapply_system_ui();
        self.screen = (size.width, size.height);
        self.tracker.resize(size.width, size.height);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.resize(size.width, size.height);
        }
        if let Some(presenter) = &mut self.presenter {
            presenter.resize(size);
        }
    }

    /// The window gained or lost focus. Lifts are not delivered once it
    /// loses it; the system bars may be back when it gains it.
    fn on_focus(&mut self, focused: bool) {
        if focused {
            self.reapply_system_ui();
            // The system's All files access page may have run meanwhile.
            if self.sync_shared_folder() {
                self.refresh_games();
                self.refresh_settings();
            }
        } else {
            self.flush_settings();
            self.modal_fingers.clear();
            self.panel_fingers.clear();
            self.release_touches();
        }
        self.host.set_window_active(focused);
    }

    /// A key press or release. The Back button opens the settings while the
    /// game runs, and cancels the input box while it is open; an input box
    /// that cannot be cancelled is submitted instead, as Back is how the soft
    /// keyboard is dismissed and the player must not be stuck behind it.
    pub fn on_key(&mut self, logical: &Key, text: Option<&str>, state: ElementState, repeat: bool) {
        let back = matches!(logical, Key::Named(NamedKey::BrowserBack));
        if matches!(self.mode, Mode::Launcher(_)) {
            self.on_launcher_key(logical, text, state, repeat);
            return;
        }
        if self.settings_key(logical, state, repeat) {
            return;
        }
        // Back closes the open diagnostic panel before it is the game's cancel key.
        if back && self.host.hud.is_open() {
            if state.is_pressed() && !repeat {
                self.host.hud.close();
                self.overlay_dirty = true;
            }
            return;
        }
        // The input box has the keyboard while it is open; a release always lets go.
        let typing = self.host.text_entry.is_some();
        if !typing && state.is_pressed() && self.developer_key(logical, repeat) {
            return;
        }
        if !typing || !state.is_pressed() {
            self.hardware_keys.key(logical, state);
        }
        if let Some(entry) = &self.host.text_entry {
            if !state.is_pressed() {
                return;
            }
            if matches!(logical, Key::Named(NamedKey::BrowserBack)) {
                if !repeat {
                    let key = if entry.is_cancellable() {
                        EntryKey::Cancel
                    } else {
                        EntryKey::Submit
                    };
                    self.host.text_entry_key(key);
                }
            } else if let Some(key) = entry_key(logical, text, repeat) {
                self.host.text_entry_key(key);
            }
        } else if back {
            // Back on the game's title menu leaves the game for the library.
            if state.is_pressed() && !repeat && self.library.is_some() && self.title.at_title() {
                self.show_library();
                return;
            }
            // Any other game: Back opens the game's settings, where Back again closes them.
            if state.is_pressed() && !repeat {
                self.open_game_drawer();
            }
        }
    }

    /// Whether a frame between two ticks is due: the chosen target rate is above the game's own
    /// and the game is running. Keeps the schedule of those frames in step with the settings.
    fn render_due(&mut self, now: Instant) -> bool {
        let wanted = self
            .session
            .settings()
            .target_fps
            .hz()
            .filter(|hz| *hz > self.fps && !self.session.freezes_game());
        let Mode::Game = self.mode else {
            self.render_timestep = None;
            return false;
        };
        match (wanted, &mut self.render_timestep) {
            (None, slot) => {
                *slot = None;
                false
            }
            (Some(hz), Some((current, render))) if *current == hz => render.advance(now) > 0,
            (Some(hz), slot) => {
                *slot = Some((hz, FixedTimestep::new(hz, now)));
                true
            }
        }
    }

    /// Draws the game's frame for a redraw. The settings stand the game still, so the frame shown
    /// is the one it froze on, and drawing it again at every frame of a drag on the drawer is
    /// what a phone cannot afford. It is drawn again only for what shapes it: the screen it fills
    /// and the extended map. Returns whether it drew.
    fn draw_game_frame(&mut self) -> bool {
        let frozen = self.session.freezes_game();
        let frame_for = (self.screen, self.session.settings().extend_map);
        let draw = !frozen || self.frozen_frame_for != Some(frame_for);
        if draw {
            // Between two ticks of a faster display the moving things are drawn part way along.
            let alpha = if frozen || self.render_timestep.is_none() {
                0.0
            } else {
                self.timestep.alpha(Instant::now())
            };
            self.host.set_render_alpha(alpha);
            let began = Instant::now();
            self.host.render();
            let spent = began.elapsed();
            self.host.record_draw(spent);
            self.pacing.note_render(spent);
        }
        self.frozen_frame_for = frozen.then_some(frame_for);
        draw
    }

    /// Opens the settings of the running game as a drawer from the right edge; a game's fingers
    /// and keys are let go, as the game stands still while it is open.
    fn open_game_drawer(&mut self) {
        let was_open = self.session.is_open();
        self.session.open();
        self.settings_touched(was_open);
    }

    /// The developer keys of a hardware keyboard, as the desktop and the browser have them: `F1`,
    /// `F3` and `F4` / `F9` open and close the diagnostic panel's tabs (engine, pictures,
    /// variables), and while it is open the arrows, `PageUp` / `PageDown` and `Tab` scroll and
    /// page it and `Escape` closes it. `F12` returns the game to its title. True when the key was
    /// one of these, so the game must not see it.
    fn developer_key(&mut self, logical: &Key, repeat: bool) -> bool {
        let open = self.host.hud.is_open();
        let key = match logical {
            Key::Named(NamedKey::F12) => {
                if !repeat {
                    self.host.return_to_title();
                }
                return true;
            }
            Key::Named(NamedKey::F1) => HudKey::Engine,
            Key::Named(NamedKey::F3) => HudKey::Pictures,
            Key::Named(NamedKey::F4 | NamedKey::F9) => HudKey::Variables,
            Key::Named(NamedKey::Escape) if open => HudKey::Close,
            Key::Named(NamedKey::ArrowLeft | NamedKey::PageUp) if open => HudKey::PagePrevious,
            Key::Named(NamedKey::ArrowRight | NamedKey::PageDown) if open => HudKey::PageNext,
            Key::Named(NamedKey::ArrowUp) if open => HudKey::ScrollUp,
            Key::Named(NamedKey::ArrowDown) if open => HudKey::ScrollDown,
            Key::Named(NamedKey::Tab) if open => HudKey::TabNext,
            _ => return false,
        };
        // Holding an arrow pages or scrolls on; the other keys act once per press.
        let paging = matches!(
            key,
            HudKey::PageNext | HudKey::PagePrevious | HudKey::ScrollUp | HudKey::ScrollDown
        );
        if paging || !repeat {
            self.host.hud_key(key);
            self.overlay_dirty = true;
        }
        true
    }

    /// A key on the library screen. The settings modal, when open, has the keys first. Back then
    /// closes a sheet or cancels the import, and on the bare list it leaves; the search field
    /// takes the typed text.
    fn on_launcher_key(
        &mut self,
        logical: &Key,
        text: Option<&str>,
        state: ElementState,
        repeat: bool,
    ) {
        if let (true, Some(mode), Mode::Launcher(scene)) =
            (state.is_pressed(), hint_mode_for(logical), &mut self.mode)
        {
            scene.set_input_hint_mode(mode);
        }
        if self.session.is_open() && self.settings_key(logical, state, repeat) {
            return;
        }
        if !state.is_pressed() {
            return;
        }
        let typing = matches!(&self.mode, Mode::Launcher(scene) if scene.wants_text_input());
        // F2 and the Start button of a controller open the settings.
        let start = matches!(logical, Key::Named(NamedKey::F2)) || is_pad_start(logical);
        if start && !typing {
            if !repeat {
                self.open_settings();
            }
            return;
        }
        let swapped = self.hardware_keys.confirm_cancel_swapped();
        let key = launcher_key(logical, swapped);
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match (key, logical) {
            // B and Escape close the search row, with its keyboard.
            (Some(LauncherKey::Cancel), _) if typing => {
                if !repeat {
                    scene.cancel();
                }
            }
            (_, Key::Named(NamedKey::BrowserBack)) if !repeat => {
                if scene.back() {
                    self.run_launcher_events();
                } else {
                    self.exit_requested = true;
                }
            }
            (_, Key::Named(NamedKey::Backspace)) if typing => scene.backspace(),
            _ if typing => {
                if let Some(text) = text.filter(|text| text.chars().all(|c| !c.is_control())) {
                    scene.type_text(text);
                }
            }
            // The focus follows a held arrow; the other buttons act once.
            (Some(LauncherKey::Focus(dx, dy)), _) => scene.move_focus(dx, dy),
            (Some(_), _) if repeat => {}
            (Some(LauncherKey::Confirm), _) => {
                scene.press_primary();
                self.run_launcher_events();
            }
            (Some(LauncherKey::Cancel), _) => {
                scene.cancel();
                self.run_launcher_events();
            }
            (Some(LauncherKey::Search), _) => scene.toggle_search(),
            (Some(LauncherKey::Details), _) => {
                scene.open_focused_actions();
            }
            (Some(LauncherKey::Layout), _) => scene.toggle_layout(),
            (Some(LauncherKey::Sort(forward)), _) => scene.step_sort(forward),
            _ => {}
        }
    }

    /// A key for the settings modal: F2 opens and closes it, and while it is open Back closes it
    /// and the arrows, Enter, Tab and Delete of a hardware keyboard edit it. True when the key was
    /// taken; a release is never taken, so no key stays held.
    fn settings_key(&mut self, logical: &Key, state: ElementState, repeat: bool) -> bool {
        if !state.is_pressed() {
            return false;
        }
        let was_open = self.session.is_open();
        // F2, or the Start button of a controller, opens the settings and closes them.
        let toggle = matches!(logical, Key::Named(NamedKey::F2)) || is_pad_start(logical);
        if !was_open && (!toggle || self.host.text_entry.is_some()) {
            return false;
        }
        if toggle {
            if !repeat {
                self.session.toggle();
                self.settings_touched(was_open);
            }
            return true;
        }
        if let Some(nav) = settings_nav(logical, self.hardware_keys.confirm_cancel_swapped()) {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
        true
    }

    /// Text the input method committed. Soft keyboards send their Enter / Done
    /// action as a newline in the commit: that submits instead of typing.
    fn on_ime_commit(&mut self, text: String) {
        if let Mode::Launcher(scene) = &mut self.mode {
            // The search field takes the text; a newline is the keyboard's Done.
            if scene.wants_text_input() {
                let typed = text.replace(['\n', '\r'], "");
                scene.type_text(&typed);
            }
            return;
        }
        if !text.contains(['\n', '\r']) {
            self.host.text_entry_key(EntryKey::Text(text));
            return;
        }
        let typed = text.trim_matches(['\n', '\r']);
        if !typed.is_empty() {
            self.host.text_entry_key(EntryKey::Text(typed.to_owned()));
        }
        self.host.text_entry_key(EntryKey::Submit);
    }

    /// The gamepad state for the next tick: the touches and the keys of a
    /// hardware keyboard or controller.
    fn input(&self) -> wolf_core::InputSnapshot {
        // The open panel is a modal: fingers on it are not the game's.
        if self.host.hud.is_open() {
            return wolf_core::InputSnapshot::default();
        }
        let mut snapshot = self.tracker.snapshot();
        snapshot.mouse = if self.tracker.is_hud_gesture() {
            wolf_core::MouseState::default()
        } else {
            self.pointer.mouse()
        };
        merge(snapshot, &self.hardware_keys.snapshot())
    }

    /// Runs the ticks that are due at `now` with the current input. While the
    /// library shows nothing runs. Two fingers resting on the game for
    /// [`LONG_PRESS_SECONDS`] return to the library.
    pub fn tick(&mut self, now: Instant) -> TickReport {
        self.poll_update_check();
        self.repeat_stick();
        // When the first of the ticks this wake-up runs is due.
        let due = self.timestep.next_tick();
        let ticks = self.timestep.advance(now);
        if matches!(self.mode, Mode::Launcher(_)) {
            self.tick_launcher(self.timestep.elapsed(ticks));
            return TickReport {
                ticks: 0,
                text_entry: None,
            };
        }
        self.step_controls_scan();
        // The settings are put to work on every tick, so an edit of the pad (opacity, size, side,
        // layout) or of the host's switches shows on the very next frame, whichever way it was
        // made. Unchanged settings cost a comparison.
        self.apply_settings();
        // The modal stands the game still; the time that passes is not caught up afterwards.
        if self.session.freezes_game() {
            return TickReport {
                ticks: 0,
                text_entry: None,
            };
        }
        let mut text_entry = None;
        if ticks > 0 {
            let typing = self.host.text_entry.is_some();
            // A finger resting on the game turns into a right click.
            self.pointer.advance(self.timestep.elapsed(ticks));
            self.host.input = self.input();
            let began = Instant::now();
            // The developer fast-forward runs several ticks for each one that is due.
            let simulated = ticks.saturating_mul(
                self.session
                    .tick_multiplier(self.hardware_keys.fast_forward_held()),
            );
            for _ in 0..simulated {
                self.host.step();
            }
            let spent = began.elapsed();
            self.host
                .record_ticks(now.saturating_duration_since(self.epoch), simulated, spent);
            self.pacing.note_ticks(TickBatch {
                due: due.saturating_duration_since(self.epoch),
                interval: self.timestep.elapsed(1),
                ran_at: began.saturating_duration_since(self.epoch),
                ticks: simulated,
                spent,
            });
            // The game's ExitGame ends the game, not the app, when there is a library to return to.
            if self.host.should_exit && self.library.is_some() {
                self.show_library();
                return TickReport {
                    ticks,
                    text_entry: None,
                };
            }
            self.tracker.advance(ticks);
            self.buzz_for_haptics();
            // A tap made between ticks has now been seen by one.
            self.pointer.end_frame();
            text_entry = self.follow_text_entry(typing);
            self.title.observe(&self.host);
            if self.library.is_some() && self.game_fingers.len() >= 2 {
                self.long_press_ticks += ticks;
                if self.long_press_ticks >= LONG_PRESS_SECONDS * self.fps {
                    self.show_library();
                    return TickReport {
                        ticks,
                        text_entry: None,
                    };
                }
            } else {
                self.long_press_ticks = 0;
            }
        }
        TickReport { ticks, text_entry }
    }

    /// The gamepad lets go of every finger when an input box opened since
    /// `was_open` or closed (its touches belong to the box meanwhile: see
    /// [`Self::on_touch`]). Returns the new state if it changed.
    fn follow_text_entry(&mut self, was_open: bool) -> Option<bool> {
        let open = self.host.text_entry.is_some();
        if open == was_open {
            return None;
        }
        self.release_touches();
        Some(open)
    }

    /// Android's `onTrimMemory(level)`: gives the engine's caches back as far as the `level` asks
    /// ([`memory_pressure_for_trim_level`]).
    pub fn on_trim_memory(&mut self, level: i32) {
        if let Some(level) = memory_pressure_for_trim_level(level) {
            self.trim_memory(level);
        }
    }

    /// The system wants memory back: the running game drops the pictures it is not showing, and
    /// the glyphs it keeps, as far as `level` asks. Logged at error level, which the phone's
    /// logcat shows, since a kill that follows needs its cause.
    fn trim_memory(&mut self, level: MemoryPressureLevel) {
        let dropped = self.host.trim_memory(level);
        log::error!("memory pressure {level:?}: dropped {dropped} cached pictures");
    }

    /// The activity lost its window: nothing may be drawn until the next
    /// `Resumed`, and no lift events will arrive for the fingers down.
    pub fn suspend(&mut self) {
        self.flush_settings();
        self.presenter = None;
        self.modal_fingers.clear();
        self.panel_fingers.clear();
        self.release_touches();
        self.host.set_window_active(false);
        self.host.input = wolf_core::InputSnapshot::default();
        self.audio.pause();
    }

    fn resume(&mut self, window: Arc<Window>) -> Result<(), PresenterError> {
        self.reapply_system_ui();
        let presenter = Presenter::new(window)?;
        self.screen = (presenter.size.width, presenter.size.height);
        self.tracker
            .resize(presenter.size.width, presenter.size.height);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.resize(presenter.size.width, presenter.size.height);
        }
        // The picker or the system's settings may have run meanwhile, and files may have come or
        // gone: list them again.
        self.sync_shared_folder();
        self.refresh_games();
        self.refresh_settings();
        presenter.window.request_redraw();
        presenter
            .window
            .set_ime_allowed(self.host.text_entry.is_some());
        let theme = presenter.window.theme();
        self.presenter = Some(presenter);
        self.set_system_theme(theme);
        self.host.set_window_active(true);
        self.audio.resume();
        self.timestep.reset(Instant::now());
        self.render_timestep = None;
        // The gap while the app was away is not a frame interval.
        self.pacing = PacingStats::new(PACING_FRAMES);
        Ok(())
    }
}

impl ApplicationHandler for MobileApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_some() {
            return;
        }
        let window = match event_loop.create_window(WindowAttributes::default()) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                log::error!("Failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        if let Err(e) = self.resume(window) {
            log::error!("Failed to create presentation surface: {e}");
            event_loop.exit();
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        self.suspend();
    }

    /// The system's `onLowMemory`, the one memory signal the activity layer passes on: as severe
    /// as `TRIM_MEMORY_RUNNING_CRITICAL`.
    fn memory_warning(&mut self, _event_loop: &ActiveEventLoop) {
        self.trim_memory(MemoryPressureLevel::Critical);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.flush_settings();
                event_loop.exit();
            }
            WindowEvent::Touch(touch) => {
                self.pointer_at = (touch.location.x, touch.location.y);
                self.on_touch(touch.id, touch.phase, touch.location.x, touch.location.y);
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer_at = (position.x, position.y);
            }
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::ThemeChanged(theme) => {
                self.set_system_theme(Some(theme));
                self.overlay_dirty = true;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.on_key(
                    &event.logical_key,
                    event.text.as_deref(),
                    event.state,
                    event.repeat,
                );
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.on_ime_commit(text),
            // Lifts are not delivered once the window loses focus.
            WindowEvent::Focused(focused) => self.on_focus(focused),
            WindowEvent::Resized(size) => {
                self.on_resize(size);
                if let Some(presenter) = &self.presenter {
                    presenter.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => match &mut self.mode {
                Mode::Game => {
                    self.sync_extend_aspect();
                    self.draw_game_frame();
                    if let Some(presenter) = &mut self.presenter {
                        let settings = self.session.settings();
                        presenter.set_display(
                            settings.scale_mode,
                            settings.portrait_position,
                            settings.filter_mode,
                        );
                        presenter.set_vsync(settings.vsync_mode);
                        presenter.set_target_fps(settings.target_fps, Some(self.fps));
                        let (width, height) = self.screen;
                        let detailed = self.session.settings().hud_mode == HudMode::Detailed;
                        self.host.set_pacing(Some(self.pacing.hud()));
                        self.host.set_audio_telemetry(self.audio.telemetry());
                        let stats = self.host.overlay_stats(detailed);
                        self.session
                            .compose_with_host(width, height, &stats, Some(&self.host));
                        let presenting = Instant::now();
                        presenter.present(&self.host, &self.tracker, self.session.layer());
                        let present = presenting.elapsed();
                        if self.render_timestep.is_some() {
                            self.host.record_frame_presented(self.epoch.elapsed());
                        }
                        self.pacing.end_frame(PresentTimes {
                            at: self.epoch.elapsed(),
                            acquire: Duration::ZERO,
                            present,
                        });
                    }
                }
                Mode::Launcher(scene) => {
                    if let Some(presenter) = &mut self.presenter {
                        presenter.set_target_fps(self.session.settings().target_fps, None);
                        let (width, height) = self.screen;
                        // The settings modal is the only thing drawn over the library.
                        let layer = self.session.is_open().then(|| {
                            self.session.compose(
                                width,
                                height,
                                &wolf_render::overlay::HudStats::default(),
                            )
                        });
                        presenter.present_launcher(scene, layer);
                    }
                }
            },
            _ => {}
        }
    }

    /// Runs the ticks that are due, requests a redraw if any ran, and sleeps
    /// until the next one. With no window the loop just waits for `Resumed`.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_none() {
            event_loop.set_control_flow(self.background_flow());
            return;
        }
        let now = Instant::now();
        let report = self.tick(now);
        let render_due = self.render_due(now);
        if self.wants_exit() {
            self.flush_settings();
            event_loop.exit();
            return;
        }
        if let Mode::Launcher(scene) = &mut self.mode
            && scene.take_dirty()
            && let Some(presenter) = &self.presenter
        {
            presenter.window.request_redraw();
        }
        // The OS may never send `Resized` after `Resumed` reported no size.
        let unreported = self
            .presenter
            .as_ref()
            .and_then(|p| unreported_size(p.size, p.window.inner_size()));
        if let Some(size) = unreported {
            self.on_resize(size);
            if let Some(presenter) = &self.presenter {
                presenter.window.request_redraw();
            }
        }
        if let Some(presenter) = &self.presenter {
            if let Some(opened) = report.text_entry {
                presenter.window.set_ime_allowed(opened);
            }
            // The library's search field raises the soft keyboard while it has the focus.
            let typing = !self.session.is_open()
                && matches!(&self.mode, Mode::Launcher(scene) if scene.wants_text_input());
            if typing != self.launcher_ime {
                self.launcher_ime = typing;
                presenter
                    .window
                    .set_ime_allowed(typing || self.host.text_entry.is_some());
            }
            // The modal freezes the game, so its own changes ask for the redraw.
            // A switch that is still sliding on the open modal asks for frames as well.
            let animating = self.session.is_animating();
            // Taken every turn, whatever the other reasons: a request is never left for later.
            let dirty = std::mem::take(&mut self.overlay_dirty);
            let session_open = self.session.is_open();
            if report.ticks > 0 || render_due || dirty || animating || (session_open && dirty) {
                presenter.window.request_redraw();
            }
        }
        let next = match &self.render_timestep {
            Some((_, render)) => render.next_tick().min(self.timestep.next_tick()),
            None => self.timestep.next_tick(),
        };
        event_loop.set_control_flow(ControlFlow::WaitUntil(next));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::Cell;
    use std::rc::Rc;
    use wolf_core::{InputSnapshot, TextInputRequest};
    use wolf_host::{AssetLoader, LauncherSpot, PortraitPosition, ScaleMode, TextEntry};

    const W: u32 = 2400;
    const H: u32 = 1080;

    fn app() -> MobileApp {
        let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
        app.on_resize(PhysicalSize::new(W, H));
        app
    }

    #[test]
    fn a_target_rate_above_the_game_rate_schedules_frames_between_ticks() {
        use wolf_host::TargetFps;
        let mut app = app();
        let start = Instant::now();
        // Auto presents once per tick, and so does a rate the game already runs at.
        assert!(!app.render_due(start));
        app.session.replace_settings(PlayerSettings {
            target_fps: TargetFps::Hz60,
            ..PlayerSettings::default()
        });
        assert!(!app.render_due(start));
        assert!(app.render_timestep.is_none());

        app.session.replace_settings(PlayerSettings {
            target_fps: TargetFps::Hz120,
            ..PlayerSettings::default()
        });
        assert!(app.render_due(start), "the schedule opens with a frame");
        assert!(matches!(app.render_timestep, Some((120, _))));
        // 120 Hz is a frame every 8.3 ms: none a millisecond on, one by the next.
        assert!(!app.render_due(start + Duration::from_millis(1)));
        assert!(app.render_due(start + Duration::from_millis(9)));

        // Back to Auto drops the schedule.
        app.session.replace_settings(PlayerSettings::default());
        assert!(!app.render_due(start + Duration::from_millis(20)));
        assert!(app.render_timestep.is_none());
    }

    #[test]
    fn trim_levels_map_to_the_pressure_they_ask_for() {
        use MemoryPressureLevel::{Critical, Hidden, Moderate};
        // TRIM_MEMORY_RUNNING_MODERATE, RUNNING_LOW, RUNNING_CRITICAL, UI_HIDDEN, BACKGROUND,
        // MODERATE, COMPLETE.
        for (level, want) in [
            (5, Some(Moderate)),
            (10, Some(Critical)),
            (15, Some(Critical)),
            (20, Some(Hidden)),
            (40, Some(Hidden)),
            (60, Some(Hidden)),
            (80, Some(Hidden)),
            (i32::MAX, Some(Hidden)),
            (0, None),
            (4, None),
            (-1, None),
            (i32::MIN, None),
            (16, None),
            (19, None),
        ] {
            assert_eq!(memory_pressure_for_trim_level(level), want, "{level}");
        }
    }

    #[test]
    fn a_trim_memory_event_drops_the_pictures_the_game_is_not_showing() {
        let mut app = app();
        let cache = |app: &mut MobileApp| {
            let texture = wolf_render::Texture::from_rgba(1, 1, vec![wolf_render::Color::WHITE]);
            app.host
                .picture_textures
                .insert("Picture/A.png".to_owned(), texture.unwrap());
        };
        cache(&mut app);
        // A level that asks for nothing leaves the cache alone.
        app.on_trim_memory(0);
        app.on_trim_memory(16);
        assert_eq!(app.host.picture_textures.len(), 1);
        app.on_trim_memory(15);
        assert!(app.host.picture_textures.is_empty(), "critical");
        cache(&mut app);
        app.on_trim_memory(20);
        assert!(app.host.picture_textures.is_empty(), "hidden");
        cache(&mut app);
        // Moderate drops what was never shown, too.
        app.on_trim_memory(5);
        assert!(app.host.picture_textures.is_empty(), "moderate");
    }

    #[test]
    fn the_system_bars_are_hidden_again_on_focus_gain_and_a_new_screen_size() {
        let mut app = app();
        let hidden = Rc::new(Cell::new(0));
        let count = hidden.clone();
        app.set_system_ui(move || count.set(count.get() + 1));
        app.on_focus(true);
        assert_eq!(hidden.get(), 1);
        app.on_focus(false);
        assert_eq!(hidden.get(), 1, "nothing to hide while unfocused");
        app.on_resize(PhysicalSize::new(H, W));
        assert_eq!(hidden.get(), 2, "rotated or folded");
    }

    #[test]
    fn a_tap_on_the_top_row_of_the_whole_screen_reaches_the_game() {
        // With the bars hidden the window is the display: its first pixel row is the game's.
        let mut app = rendered();
        let top = app.map_point(1200.0, 0.0).expect("on the screen");
        assert!(top.inside);
        assert_eq!(top.position.1, 0);
        let bottom = app
            .map_point(1200.0, f64::from(H) - 1.0)
            .expect("on the screen");
        assert!(bottom.inside);
        assert_eq!(bottom.position.1, app.host().framebuffer.height as i32 - 1);
        app.on_touch(1, TouchPhase::Started, 1200.0, 0.0);
        tick(&mut app);
        assert!(app.host().input.mouse.left);
        assert_eq!(app.host().input.mouse.y, 0);
    }

    #[test]
    fn a_window_that_grew_without_a_resize_event_is_found() {
        let none = PhysicalSize::new(0, 0);
        let screen = PhysicalSize::new(W, H);
        assert_eq!(unreported_size(none, screen), Some(screen));
        assert_eq!(unreported_size(none, none), None, "still no geometry");
        assert_eq!(unreported_size(screen, screen), None, "already bound");
        assert_eq!(
            unreported_size(PhysicalSize::new(W, 0), screen),
            Some(screen)
        );
    }

    /// Runs the one tick that is next due.
    fn tick(app: &mut MobileApp) -> TickReport {
        let due = app.timestep.next_tick();
        app.tick(due)
    }

    fn open_input_box(app: &mut MobileApp, cancellable: bool) {
        app.host.text_entry = Some(TextEntry::new(&TextInputRequest {
            max_chars: 8,
            initial: None,
            cancellable,
        }));
    }

    fn back() -> Key {
        Key::Named(NamedKey::BrowserBack)
    }

    #[test]
    fn touches_reach_the_engine_on_the_next_tick() {
        let mut app = app();
        let confirm = app.tracker().layout().confirm;
        app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
        let report = tick(&mut app);
        assert!(report.ticks > 0);
        assert!(app.host().input.action);
        app.on_touch(1, TouchPhase::Ended, confirm.x, confirm.y);
        tick(&mut app);
        assert_eq!(app.host().input, InputSnapshot::default());
    }

    /// An app that has drawn a frame, so the viewport the surface presents
    /// the game in is known.
    fn rendered() -> MobileApp {
        let mut app = app();
        app.host.render();
        app
    }

    /// Where the game is drawn on the app's screen, as the player's settings place it.
    fn game_view(app: &MobileApp) -> Viewport {
        let frame = app.host().presentation();
        let settings = app.session.settings();
        Viewport::for_mode(
            settings.scale_mode,
            settings.portrait_position,
            frame.width,
            frame.height,
            app.screen.0,
            app.screen.1,
        )
    }

    /// The screen position of logical game pixel `(x, y)`'s centre, under the
    /// viewport the surface is presented in.
    fn screen_of(app: &MobileApp, (x, y): (f64, f64)) -> (f64, f64) {
        let view = game_view(app);
        let logical = (
            f64::from(app.host().framebuffer.width),
            f64::from(app.host().framebuffer.height),
        );
        (
            f64::from(view.x) + (x + 0.5) * f64::from(view.width) / logical.0,
            f64::from(view.y) + (y + 0.5) * f64::from(view.height) / logical.1,
        )
    }

    /// A point on the game that no control of the gamepad covers.
    const GAME: (f64, f64) = (100.0, 20.0);

    #[test]
    fn a_tap_on_the_game_is_a_click_at_the_pixel_under_the_finger() {
        let mut app = rendered();
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, x, y);
        tick(&mut app);
        let mouse = app.host().input.mouse;
        assert_eq!(
            (mouse.left, mouse.right, mouse.middle),
            (true, false, false)
        );
        assert_eq!((f64::from(mouse.x), f64::from(mouse.y)), GAME);
        // Sliding follows the finger; lifting lets go.
        let (x, y) = screen_of(&app, (120.0, 30.0));
        app.on_touch(1, TouchPhase::Moved, x, y);
        tick(&mut app);
        assert_eq!(
            (app.host().input.mouse.x, app.host().input.mouse.y),
            (120, 30)
        );
        app.on_touch(1, TouchPhase::Ended, x, y);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
    }

    /// Runs `ticks` ticks, returning the mouse each one saw.
    fn mouse_over(app: &mut MobileApp, ticks: usize) -> Vec<wolf_core::MouseState> {
        (0..ticks)
            .map(|_| {
                tick(app);
                app.host().input.mouse
            })
            .collect()
    }

    #[test]
    fn a_finger_resting_on_the_game_for_half_a_second_is_one_right_click() {
        let mut app = rendered();
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, x, y);
        let first = mouse_over(&mut app, 29);
        assert!(first.iter().all(|mouse| mouse.left && !mouse.right));
        let rest = mouse_over(&mut app, 10);
        assert!(
            rest.iter().all(|mouse| mouse.right && !mouse.left),
            "{rest:?}"
        );
        assert_eq!((f64::from(rest[0].x), f64::from(rest[0].y)), GAME);
        // Moving afterwards fires nothing more; lifting lets go.
        let (x, y) = screen_of(&app, (150.0, 90.0));
        app.on_touch(1, TouchPhase::Moved, x, y);
        let moved = mouse_over(&mut app, 3);
        assert!(moved.iter().all(|mouse| mouse.right && !mouse.left));
        assert_eq!((moved[0].x, moved[0].y), (150, 90));
        app.on_touch(1, TouchPhase::Ended, x, y);
        let lifted = mouse_over(&mut app, 2);
        assert!(lifted.iter().all(|mouse| !mouse.right && !mouse.left));
    }

    /// A message typed out on the running game, as an event would show it.
    fn open_message(app: &mut MobileApp) {
        use wolf_parsers::{EventCommand, WolfString};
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
        app.host.events.interpreter.start(scope, &[message]);
        for _ in 0..100 {
            tick(app);
        }
        assert!(app.host().events.shown_message().is_some());
    }

    /// Taps `at` (logical game pixels) with `fingers` fingers together.
    fn tap(app: &mut MobileApp, at: (f64, f64), fingers: u64) {
        let (x, y) = screen_of(app, at);
        for id in 1..=fingers {
            app.on_touch(id, TouchPhase::Started, x + 4.0 * id as f64, y);
        }
        tick(app);
        for id in 1..=fingers {
            app.on_touch(id, TouchPhase::Ended, x + 4.0 * id as f64, y);
        }
        tick(app);
    }

    fn middle_of_the_message(app: &MobileApp) -> (f64, f64) {
        let (left, top, width, height) = app.host().message_window_box().unwrap();
        (
            f64::from(left) + f64::from(width) / 2.0,
            f64::from(top) + f64::from(height) / 2.0,
        )
    }

    #[test]
    fn a_tap_anywhere_confirms_a_message_for_a_game_that_ignores_the_mouse() {
        // Anywhere on the game, not only on the window.
        let mut app = rendered();
        open_message(&mut app);
        tap(&mut app, (100.0, 20.0), 1);
        assert_eq!(app.host().events.shown_message(), None);
        let mut app = rendered();
        open_message(&mut app);
        let inside = middle_of_the_message(&app);
        tap(&mut app, inside, 1);
        assert_eq!(app.host().events.shown_message(), None);
    }

    #[test]
    fn a_two_finger_tap_is_a_cancel_press() {
        let mut app = rendered();
        open_message(&mut app);
        tap(&mut app, (100.0, 20.0), 2);
        assert_eq!(app.host().events.shown_message(), None);
    }

    #[test]
    fn a_tap_shorter_than_a_tick_is_still_one_click() {
        let mut app = rendered();
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, x, y);
        app.on_touch(1, TouchPhase::Ended, x, y);
        tick(&mut app);
        assert!(app.host().input.mouse.left, "seen by the tick that follows");
        tick(&mut app);
        assert!(!app.host().input.mouse.left, "and only by that one");
    }

    #[test]
    fn a_tap_in_the_margin_beside_the_game_is_no_click() {
        // 2400 x 1080 holds a 4:3 game with bars at the sides.
        let mut app = rendered();
        app.on_touch(1, TouchPhase::Started, 100.0, 540.0);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
        // Sliding onto the game does not start one.
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Moved, x, y);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
    }

    #[test]
    fn a_finger_on_a_control_of_the_gamepad_is_not_the_mouse() {
        // A 1280 x 720 screen: the game fills 960 x 720 and the D-pad is
        // drawn over its left edge.
        let mut app = rendered();
        app.on_resize(PhysicalSize::new(1280, 720));
        let dpad = app.tracker().layout().dpad;
        let (x, y) = (dpad.x, dpad.y - dpad.radius * 0.5);
        assert!(
            app.map_point(x, y).is_some_and(|at| at.inside),
            "over the game"
        );
        app.on_touch(1, TouchPhase::Started, x, y);
        tick(&mut app);
        assert!(app.host().input.up);
        assert!(!app.host().input.mouse.left);
        // Sliding onto the rest of the game does not make it one.
        let (gx, gy) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Moved, gx, gy);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
        // A finger on the game still is, while the thumb steers.
        app.on_touch(2, TouchPhase::Started, gx, gy);
        tick(&mut app);
        assert!(app.host().input.mouse.left);
        assert!(app.host().input.up);
    }

    #[test]
    fn a_three_finger_tap_steps_the_hud_through_its_tabs() {
        use wolf_render::HudTab;
        let mut app = rendered();
        let fingers = [(50.0, 50.0), (120.0, 60.0), (200.0, 100.0)].map(|at| screen_of(&app, at));
        let tabs: Vec<HudTab> = (0..6)
            .map(|_| {
                for (id, at) in (1..).zip(fingers) {
                    app.on_touch(id, TouchPhase::Started, at.0, at.1);
                }
                tick(&mut app);
                for (id, at) in (1..).zip(fingers) {
                    app.on_touch(id, TouchPhase::Ended, at.0, at.1);
                }
                app.host().hud.tab()
            })
            .collect();
        assert_eq!(
            tabs,
            [
                HudTab::Engine,
                HudTab::Pictures,
                HudTab::Variables,
                HudTab::Audio,
                HudTab::Events,
                HudTab::None
            ]
        );
    }

    #[test]
    fn a_tap_on_the_open_panel_presses_it_and_never_reaches_the_game() {
        let mut app = rendered();
        let (w, h) = app.screen;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        // The panel is drawn before a finger can press it; its presses are served by the ticks.
        app.session
            .compose_with_host(w, h, &wolf_render::HudStats::default(), Some(&app.host));
        let center = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        app.on_touch(1, TouchPhase::Started, center.0, center.1);
        tick(&mut app);
        assert!(!app.host().input.mouse.left, "the finger is the panel's");
        app.on_touch(1, TouchPhase::Ended, center.0, center.1);
        tick(&mut app);
        assert!(app.host().hud.is_open(), "a tap on the card keeps it open");

        // A tap on the backdrop outside the card closes it, on the lift.
        app.on_touch(2, TouchPhase::Started, 1.0, 1.0);
        tick(&mut app);
        assert!(app.host().hud.is_open(), "not before the finger lifts");
        app.on_touch(2, TouchPhase::Ended, 1.0, 1.0);
        tick(&mut app);
        assert!(!app.host().hud.is_open());
        assert!(app.panel_fingers.is_empty());
    }

    #[test]
    fn dragging_on_the_open_panel_scrolls_it_without_pressing_anything() {
        let mut app = rendered();
        let (w, h) = app.screen;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        let (x, y) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        app.on_touch(1, TouchPhase::Started, x, y);
        app.on_touch(1, TouchPhase::Moved, x, y - 30.0);
        assert_eq!(app.host().hud.scroll(), 1, "a line toward the end");
        app.on_touch(1, TouchPhase::Moved, x, y - 70.0);
        assert_eq!(
            app.host().hud.scroll(),
            2,
            "and another from the new anchor"
        );
        // The lift of a drag outside the card would close the panel were it a tap.
        app.on_touch(1, TouchPhase::Ended, x, y - 70.0);
        assert!(app.host().hud.is_open());
    }

    #[test]
    fn a_finger_that_began_before_the_panel_opened_still_lifts_for_the_game() {
        let mut app = rendered();
        let at = screen_of(&app, (50.0, 50.0));
        app.on_touch(1, TouchPhase::Started, at.0, at.1);
        tick(&mut app);
        assert!(app.host().input.mouse.left);
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        app.on_touch(1, TouchPhase::Ended, at.0, at.1);
        app.host.hud.close();
        tick(&mut app);
        assert!(!app.host().input.mouse.left, "the game's finger let go");
    }

    #[test]
    fn the_panel_idles_the_game_input_while_open() {
        let mut app = rendered();
        let (w, h) = app.screen;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        app.on_touch(
            1,
            TouchPhase::Started,
            f64::from(w) / 2.0,
            f64::from(h) / 2.0,
        );
        assert_eq!(app.input(), wolf_core::InputSnapshot::default());
    }

    #[test]
    fn back_closes_the_open_panel_before_it_opens_the_settings() {
        let mut app = rendered();
        let back = Key::Named(NamedKey::BrowserBack);
        app.host.hud.toggle(wolf_render::HudTab::Pictures);
        app.on_key(&back, None, ElementState::Pressed, false);
        assert!(!app.host().hud.is_open(), "the first Back closes the panel");
        assert!(!app.session.is_open(), "and does not open the settings");
        app.on_key(&back, None, ElementState::Released, false);

        app.on_key(&back, None, ElementState::Pressed, false);
        assert!(app.session.is_open(), "the next Back opens the settings");
    }

    fn key_down(app: &mut MobileApp, key: &Key) {
        app.on_key(key, None, ElementState::Pressed, false);
    }

    fn key_up(app: &mut MobileApp, key: &Key) {
        app.on_key(key, None, ElementState::Released, false);
    }

    #[test]
    fn a_hardware_keyboard_or_controller_plays_the_game() {
        let mut app = rendered();
        for (key, check) in [
            (
                Key::Named(NamedKey::ArrowUp),
                (|i: &wolf_core::InputSnapshot| i.up) as fn(&wolf_core::InputSnapshot) -> bool,
            ),
            (Key::Named(NamedKey::ArrowDown), |i| i.down),
            (Key::Named(NamedKey::ArrowLeft), |i| i.left),
            (Key::Named(NamedKey::ArrowRight), |i| i.right),
            (Key::Named(NamedKey::Enter), |i| i.action),
            (Key::Named(NamedKey::Space), |i| i.action),
            (Key::Character("z".into()), |i| i.action),
            (Key::Named(NamedKey::Escape), |i| i.cancel),
            (Key::Character("x".into()), |i| i.cancel),
            (Key::Named(NamedKey::Shift), |i| i.sub),
            (Key::Character("c".into()), |i| i.sub),
        ] {
            key_down(&mut app, &key);
            assert!(check(&app.input()), "{key:?} held");
            key_up(&mut app, &key);
            assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "{key:?}");
        }
    }

    #[test]
    fn hardware_keys_join_the_touch_gamepad_and_command_123_sees_them() {
        let mut app = rendered();
        key_down(&mut app, &Key::Named(NamedKey::ArrowLeft));
        key_down(&mut app, &Key::Named(NamedKey::Enter));
        // Escape is the cancel key beside them.
        key_down(&mut app, &Key::Named(NamedKey::Escape));
        let input = app.input();
        assert!(input.left && input.action && input.cancel);
        assert_eq!(
            input.pad_buttons & 0b11,
            0b11,
            "confirm is pad button 1 and cancel pad button 2"
        );
        for code in ["ArrowLeft", "Enter", "Escape"] {
            assert!(
                input.keys.is_held(wolf_core::dik_code(code).unwrap()),
                "{code}"
            );
        }
        key_up(&mut app, &Key::Named(NamedKey::Enter));
        assert!(!app.input().action);
    }

    #[test]
    fn the_fast_forward_key_multiplies_the_ticks_of_a_frame_when_unlocked() {
        let mut app = rendered();
        app.session.replace_settings(PlayerSettings {
            developer_options: true,
            fast_forward_speed: 3,
            ..PlayerSettings::default()
        });
        let ticks = |app: &MobileApp| app.host().tick_count;
        let before = ticks(&app);
        tick(&mut app);
        assert_eq!(ticks(&app) - before, 1);
        key_down(&mut app, &Key::Named(NamedKey::F5));
        let before = ticks(&app);
        tick(&mut app);
        assert_eq!(ticks(&app) - before, 3);
        key_up(&mut app, &Key::Named(NamedKey::F5));
        key_down(&mut app, &Key::Character("`".into()));
        let before = ticks(&app);
        tick(&mut app);
        assert_eq!(ticks(&app) - before, 3, "the backquote too");
        key_up(&mut app, &Key::Character("`".into()));
        app.session.replace_settings(PlayerSettings::default());
        key_down(&mut app, &Key::Named(NamedKey::F5));
        let before = ticks(&app);
        tick(&mut app);
        assert_eq!(ticks(&app) - before, 1, "locked");
    }

    #[test]
    fn the_fast_forward_switch_multiplies_the_ticks_without_a_key_or_developer_mode() {
        let mut app = rendered();
        app.session.replace_settings(PlayerSettings {
            fast_forward_latch: true,
            fast_forward_speed: 4,
            ..PlayerSettings::default()
        });
        let before = app.host().tick_count;
        tick(&mut app);
        assert_eq!(app.host().tick_count - before, 4);
        app.session.replace_settings(PlayerSettings::default());
        let before = app.host().tick_count;
        tick(&mut app);
        assert_eq!(app.host().tick_count - before, 1, "switched off");
    }

    #[test]
    fn the_ticks_and_frames_feed_the_pacing_line() {
        let mut app = rendered();
        tick(&mut app);
        tick(&mut app);
        assert_eq!(app.pacing.summary().ticks, 2);
        assert_eq!(app.pacing.summary().double_tick_wakes, 0);
        // A wake-up that is late by two ticks runs both: a catch-up.
        let due = app.timestep.next_tick();
        let late = due + app.timestep.elapsed(1) + Duration::from_millis(5);
        assert_eq!(app.tick(late).ticks, 2);
        let summary = app.pacing.summary();
        assert_eq!((summary.ticks, summary.double_tick_wakes), (4, 1));
        assert!(app.pacing.hud().double_ticks >= 1);
        // A frame drawn and presented is a record of the ring.
        assert!(app.draw_game_frame());
        app.pacing.end_frame(PresentTimes {
            at: app.epoch.elapsed(),
            acquire: Duration::ZERO,
            present: Duration::ZERO,
        });
        let records = app.pacing.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].ticks, 4);
    }

    #[test]
    fn the_game_is_not_drawn_again_while_the_settings_hold_it_still() {
        let mut app = rendered();
        assert!(app.draw_game_frame(), "an open game draws every frame");
        assert!(app.draw_game_frame());
        app.open_game_drawer();
        assert!(app.session.freezes_game());
        assert!(
            app.draw_game_frame(),
            "once more, for the frame it freezes on"
        );
        app.host.record_draw(Duration::from_secs(1));
        for _ in 0..3 {
            assert!(!app.draw_game_frame(), "the frozen frame is left as it is");
        }
        assert_eq!(app.host.overlay_stats(false).draw_time_us, 1_000_000);
        // A new screen shape, or the extended map, shows behind the drawer.
        app.screen = (app.screen.0 + 2, app.screen.1);
        assert!(app.draw_game_frame());
        assert!(!app.draw_game_frame());
        let mut settings = app.session.settings().clone();
        settings.extend_map = !settings.extend_map;
        app.session.replace_settings(settings);
        assert!(app.draw_game_frame());
        assert!(!app.draw_game_frame());
        // Closed, the game draws again at every frame.
        app.session.close();
        assert!(app.draw_game_frame());
        assert!(app.draw_game_frame());
    }

    #[test]
    fn the_start_button_of_a_controller_opens_and_closes_the_settings() {
        let mut app = rendered();
        let start = Key::Unidentified(NativeKey::Android(108));
        key_down(&mut app, &start);
        assert!(app.session.is_open());
        key_up(&mut app, &start);
        key_down(&mut app, &start);
        assert!(!app.session.is_open(), "the second press closes them");
        key_up(&mut app, &start);
        assert!(
            !app.hardware_keys.any(),
            "the game was not given the button"
        );
    }

    #[test]
    fn the_controller_layout_of_the_settings_swaps_the_confirm_and_cancel_buttons() {
        let mut app = rendered();
        let button_a = Key::Unidentified(NativeKey::Android(96));
        key_down(&mut app, &button_a);
        assert!(
            app.input().action && !app.input().cancel,
            "Xbox: A confirms"
        );
        key_up(&mut app, &button_a);
        app.session.replace_settings(PlayerSettings {
            pad_confirm_cancel_swap: true,
            ..PlayerSettings::default()
        });
        tick(&mut app);
        key_down(&mut app, &button_a);
        assert!(
            app.input().cancel && !app.input().action,
            "Nintendo: A cancels"
        );
        key_up(&mut app, &button_a);
    }

    #[test]
    fn extend_map_presents_the_wider_frame_and_maps_touches_across_it() {
        let mut app = app();
        app.session.replace_settings(PlayerSettings {
            extend_map: true,
            ..PlayerSettings::default()
        });
        app.sync_extend_aspect();
        app.host.render();
        // A 2400 x 1080 screen over the 320 x 240 game: 533 columns of map, made 534.
        assert_eq!(app.host().scene_size(), (534, 240));
        // Small games draw their windows larger: the frame has the scene's shape at that scale.
        let shown = app.host().shown_frame();
        assert_eq!(shown.width * 240, 534 * shown.height);
        let middle = app.map_point(1200.0, 540.0).unwrap();
        assert!(middle.inside);
        assert!((159..=161).contains(&middle.position.0), "{middle:?}");
        assert!((119..=121).contains(&middle.position.1), "{middle:?}");
        let margin = app.map_point(200.0, 540.0).unwrap();
        assert!(margin.inside && margin.position.0 < 0, "{margin:?}");
        // Off again: the game's own frame and the plain mapping.
        app.session.replace_settings(PlayerSettings::default());
        app.sync_extend_aspect();
        app.host.render();
        assert_eq!(app.host().scene_size(), (320, 240));
    }

    #[test]
    fn the_pointer_takes_the_long_press_time_from_the_settings() {
        let mut app = rendered();
        app.session.replace_settings(PlayerSettings {
            long_press_ms: 1500,
            ..PlayerSettings::default()
        });
        tick(&mut app);
        assert_eq!(app.pointer.long_press_ms(), 1500);
    }

    #[test]
    fn hardware_keys_let_go_when_the_window_loses_focus_or_suspends_or_a_modal_opens() {
        let mut app = rendered();
        let held = |app: &mut MobileApp| {
            key_down(app, &Key::Named(NamedKey::ArrowRight));
            key_down(app, &Key::Character("z".into()));
            key_down(app, &Key::Named(NamedKey::Control));
            assert!(app.input().right && app.input().action);
        };
        held(&mut app);
        app.on_focus(false);
        assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "focus");
        held(&mut app);
        app.suspend();
        assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "suspend");
        held(&mut app);
        key_down(&mut app, &Key::Named(NamedKey::F2));
        assert!(app.session.is_open());
        assert_eq!(app.input(), wolf_core::InputSnapshot::default(), "modal");
        // The release that arrives meanwhile is harmless.
        key_up(&mut app, &Key::Named(NamedKey::ArrowRight));
        assert_eq!(app.input(), wolf_core::InputSnapshot::default());
    }

    #[test]
    fn the_modal_takes_the_keys_the_game_would_have() {
        let mut app = rendered();
        key_down(&mut app, &Key::Named(NamedKey::F2));
        assert!(app.session.is_open());
        key_down(&mut app, &Key::Named(NamedKey::ArrowDown));
        key_down(&mut app, &Key::Named(NamedKey::Enter));
        assert_eq!(app.input(), wolf_core::InputSnapshot::default());
    }

    #[test]
    fn ctrl_held_is_no_clip_for_the_host() {
        let mut app = rendered();
        assert!(!app.host.events.world.no_clip);
        key_down(&mut app, &Key::Named(NamedKey::Control));
        app.apply_settings();
        assert!(app.host.events.world.no_clip);
        key_up(&mut app, &Key::Named(NamedKey::Control));
        app.apply_settings();
        assert!(!app.host.events.world.no_clip);
    }

    #[test]
    fn the_function_keys_open_the_panels_and_f12_returns_to_the_title() {
        use wolf_render::HudTab;
        let mut app = rendered();
        for (key, tab) in [
            (NamedKey::F1, HudTab::Engine),
            (NamedKey::F3, HudTab::Pictures),
            (NamedKey::F4, HudTab::Variables),
        ] {
            key_down(&mut app, &Key::Named(key));
            key_up(&mut app, &Key::Named(key));
            assert_eq!(app.host().hud.tab(), tab, "{key:?}");
            // The same key again closes it.
            key_down(&mut app, &Key::Named(key));
            key_up(&mut app, &Key::Named(key));
            assert!(!app.host().hud.is_open(), "{key:?} again");
        }
        key_down(&mut app, &Key::Named(NamedKey::F9));
        assert_eq!(app.host().hud.tab(), HudTab::Variables);
        // A held key repeats nothing.
        app.on_key(&Key::Named(NamedKey::F9), None, ElementState::Pressed, true);
        assert_eq!(app.host().hud.tab(), HudTab::Variables);
        app.host.hud.close();
        let returns = app.host().title_returns;
        key_down(&mut app, &Key::Named(NamedKey::F12));
        assert_eq!(app.host().title_returns, returns.wrapping_add(1));
        app.on_key(
            &Key::Named(NamedKey::F12),
            None,
            ElementState::Pressed,
            true,
        );
        assert_eq!(app.host().title_returns, returns.wrapping_add(1), "once");
        assert_eq!(
            app.input(),
            wolf_core::InputSnapshot::default(),
            "no game key"
        );
    }

    #[test]
    fn an_open_panel_takes_the_arrows_and_page_keys_and_escape_closes_it() {
        use wolf_render::HudTab;
        let mut app = rendered();
        app.host.hud.toggle(HudTab::Variables);
        let page = app.host().hud.page();
        key_down(&mut app, &Key::Named(NamedKey::PageDown));
        key_up(&mut app, &Key::Named(NamedKey::PageDown));
        assert_eq!(app.host().hud.page(), page + 1, "PageDown pages on");
        key_down(&mut app, &Key::Named(NamedKey::PageUp));
        key_up(&mut app, &Key::Named(NamedKey::PageUp));
        assert_eq!(app.host().hud.page(), page);
        // The arrows are the panel's, and a key held through the opening is not stuck.
        key_down(&mut app, &Key::Named(NamedKey::ArrowDown));
        assert_eq!(app.input(), wolf_core::InputSnapshot::default());
        key_up(&mut app, &Key::Named(NamedKey::ArrowDown));
        key_down(&mut app, &Key::Named(NamedKey::Escape));
        assert!(!app.host().hud.is_open());
        key_up(&mut app, &Key::Named(NamedKey::Escape));
        assert_eq!(app.input(), wolf_core::InputSnapshot::default());
        // With the panel closed, Escape is the game's cancel again.
        key_down(&mut app, &Key::Named(NamedKey::Escape));
        assert!(app.input().cancel);
    }

    #[test]
    fn the_modal_covers_the_panel_for_touches() {
        let mut app = rendered();
        let (w, h) = app.screen;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        app.session.toggle();
        app.on_touch(
            1,
            TouchPhase::Started,
            f64::from(w) / 2.0,
            f64::from(h) / 2.0,
        );
        assert!(app.panel_fingers.is_empty(), "the modal owns the finger");
        assert!(app.session.is_open());
    }

    #[test]
    fn a_three_finger_hud_tap_never_clicks_the_game() {
        let mut app = rendered();
        let fingers = [(50.0, 50.0), (120.0, 60.0), (200.0, 100.0)].map(|at| screen_of(&app, at));
        for (id, at) in (1..).zip(fingers) {
            app.on_touch(id, TouchPhase::Started, at.0, at.1);
        }
        tick(&mut app);
        assert!(!app.host().input.mouse.left, "three fingers down");
        for (id, at) in (1..).zip(fingers) {
            app.on_touch(id, TouchPhase::Ended, at.0, at.1);
            tick(&mut app);
            assert!(!app.host().input.mouse.left, "finger {id} up");
        }
        assert_eq!(app.host().hud.tab(), wolf_render::HudTab::Engine);
        // The panel is open now, and owns the next finger.
        app.on_touch(4, TouchPhase::Started, fingers[0].0, fingers[0].1);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
        app.on_touch(4, TouchPhase::Ended, fingers[0].0, fingers[0].1);
        // With the panel closed the next single finger is a click again.
        app.host.hud.close();
        app.on_touch(5, TouchPhase::Started, fingers[0].0, fingers[0].1);
        tick(&mut app);
        assert!(app.host().input.mouse.left);
    }

    #[test]
    fn the_first_finger_on_the_game_drives_the_mouse_alone() {
        let mut app = rendered();
        let first = screen_of(&app, (50.0, 50.0));
        let second = screen_of(&app, (200.0, 100.0));
        app.on_touch(1, TouchPhase::Started, first.0, first.1);
        app.on_touch(2, TouchPhase::Started, second.0, second.1);
        app.on_touch(2, TouchPhase::Moved, second.0 + 5.0, second.1);
        tick(&mut app);
        let mouse = app.host().input.mouse;
        assert_eq!((mouse.left, mouse.x, mouse.y), (true, 50, 50));
        // Lifting the first lets go; the second does not take over.
        app.on_touch(1, TouchPhase::Ended, first.0, first.1);
        tick(&mut app);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
        app.on_touch(2, TouchPhase::Moved, second.0, second.1);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
    }

    #[test]
    fn a_cancelled_touch_or_a_suspend_lets_go_of_the_mouse() {
        let mut app = rendered();
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, x, y);
        tick(&mut app);
        app.on_touch(1, TouchPhase::Cancelled, x, y);
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
        app.on_touch(2, TouchPhase::Started, x, y);
        app.suspend();
        assert_eq!(app.host().input, InputSnapshot::default());
        tick(&mut app);
        assert!(!app.host().input.mouse.left);
    }

    #[test]
    fn an_input_box_takes_the_touches_and_lets_go_of_the_mouse() {
        let mut app = rendered();
        let (x, y) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, x, y);
        tick(&mut app);
        assert!(app.host().input.mouse.left);
        // The box opens during a tick: the finger on the game is let go.
        open_input_box(&mut app, true);
        assert_eq!(app.follow_text_entry(false), Some(true));
        assert!(!app.input().mouse.left);
        // A tap while the box is open is not a click.
        app.on_touch(2, TouchPhase::Started, x, y);
        assert!(!app.input().mouse.left);
    }

    #[test]
    fn a_cancelled_touch_lifts_the_finger() {
        let mut app = app();
        let cancel = app.tracker().layout().cancel;
        app.on_touch(3, TouchPhase::Started, cancel.x, cancel.y);
        app.on_touch(3, TouchPhase::Moved, cancel.x + 1.0, cancel.y);
        assert!(app.tracker().snapshot().cancel);
        app.on_touch(3, TouchPhase::Cancelled, 0.0, 0.0);
        assert!(!app.tracker().snapshot().cancel);
    }

    #[test]
    fn nothing_ticks_before_the_schedule_is_due() {
        let mut app = app();
        assert_eq!(app.tick(Instant::now()).ticks, 0);
    }

    #[test]
    fn escape_is_the_cancel_key_and_the_back_button_is_not() {
        let mut app = app();
        let escape = Key::Named(NamedKey::Escape);
        app.on_key(&escape, None, ElementState::Pressed, false);
        tick(&mut app);
        assert!(app.host().input.cancel);
        app.on_key(&escape, None, ElementState::Released, false);
        tick(&mut app);
        assert!(!app.host().input.cancel);
        // The system's Back button opens the settings and the game never sees it as a key.
        app.on_key(&back(), None, ElementState::Pressed, false);
        tick(&mut app);
        assert!(app.session.is_open());
        assert!(!app.host().input.cancel);
    }

    #[test]
    fn other_keys_do_nothing_outside_the_input_box() {
        // Z, X, C, Enter, the arrows and the like are the game's keys
        // ([`crate::hardware_keys`]); a letter without a binding does nothing.
        let mut app = app();
        app.on_key(
            &Key::Character("q".into()),
            Some("q"),
            ElementState::Pressed,
            false,
        );
        tick(&mut app);
        assert_eq!(app.host().input, InputSnapshot::default());
    }

    #[test]
    fn the_gamepad_steps_aside_while_the_input_box_is_open() {
        let mut app = app();
        let layout = *app.tracker().layout();
        let confirm = layout.confirm;
        app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
        open_input_box(&mut app, true);
        assert_eq!(app.follow_text_entry(false), Some(true));
        assert!(app.tracker().is_enabled(), "the controls stay on screen");
        assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
        // A touch on the D-pad or the sub button is not a game input, and
        // nothing is reported twice.
        for control in [layout.dpad, layout.sub] {
            app.on_touch(2, TouchPhase::Started, control.x, control.y);
            assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
        }
        assert_eq!(app.follow_text_entry(true), None);

        app.host.text_entry = None;
        assert_eq!(app.follow_text_entry(true), Some(false));
        app.on_touch(3, TouchPhase::Started, confirm.x, confirm.y);
        assert!(app.tracker().snapshot().action);
    }

    #[test]
    fn the_confirm_button_submits_the_input_box() {
        let mut app = app();
        open_input_box(&mut app, false);
        app.on_ime_commit("hi".into());
        let confirm = app.tracker().layout().confirm;
        app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
        assert!(app.host().text_entry.is_none(), "the box ended");
        assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
        // The lift after the box closed is harmless.
        app.on_touch(1, TouchPhase::Ended, confirm.x, confirm.y);
        assert_eq!(app.tracker().snapshot(), InputSnapshot::default());
    }

    #[test]
    fn the_cancel_button_cancels_only_a_cancellable_input_box() {
        let mut app = app();
        let cancel = app.tracker().layout().cancel;
        open_input_box(&mut app, false);
        app.on_touch(1, TouchPhase::Started, cancel.x, cancel.y);
        assert!(app.host().text_entry.is_some());

        open_input_box(&mut app, true);
        app.on_touch(2, TouchPhase::Started, cancel.x, cancel.y);
        assert!(app.host().text_entry.is_none());
    }

    #[test]
    fn a_newline_commit_submits_the_input_box() {
        let mut app = app();
        open_input_box(&mut app, true);
        app.on_ime_commit("ab".into());
        assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "ab");
        app.on_ime_commit("c\n".into());
        assert!(app.host().text_entry.is_none(), "typed and submitted");

        // A bare Enter commit submits what was typed without adding a line.
        open_input_box(&mut app, true);
        app.on_ime_commit("ab".into());
        app.on_ime_commit("\r\n".into());
        assert!(app.host().text_entry.is_none());
    }

    #[test]
    fn back_submits_an_input_box_that_cannot_be_cancelled() {
        let mut app = app();
        open_input_box(&mut app, false);
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(app.host().text_entry.is_none(), "the player is not stuck");
        assert!(!app.session.is_open());
    }

    #[test]
    fn typed_text_goes_to_the_input_box() {
        let mut app = app();
        open_input_box(&mut app, true);
        for (key, text) in [("w", "w"), ("o", "o")] {
            app.on_key(
                &Key::Character(key.into()),
                Some(text),
                ElementState::Pressed,
                false,
            );
        }
        assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "wo");
        app.on_key(
            &Key::Named(NamedKey::Backspace),
            None,
            ElementState::Pressed,
            false,
        );
        assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "w");
        // Releases are not edits.
        app.on_key(
            &Key::Character("x".into()),
            Some("x"),
            ElementState::Released,
            false,
        );
        assert_eq!(app.host().text_entry.as_ref().unwrap().text(), "w");
    }

    #[test]
    fn back_cancels_the_input_box_instead_of_the_game() {
        let mut app = app();
        open_input_box(&mut app, true);
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(app.host().text_entry.is_none(), "the box ended");
        assert!(!app.session.is_open(), "and the settings stay shut");
    }

    #[test]
    fn suspending_lets_go_of_everything() {
        let mut app = app();
        let confirm = app.tracker().layout().confirm;
        app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
        app.on_key(
            &Key::Named(NamedKey::Escape),
            None,
            ElementState::Pressed,
            false,
        );
        tick(&mut app);
        assert!(app.host().input.action && app.host().input.cancel);

        app.suspend();
        assert!(!app.is_presenting());
        assert_eq!(app.host().input, InputSnapshot::default());
        tick(&mut app);
        assert_eq!(app.host().input, InputSnapshot::default());
        // The engine kept running state: it can tick on after the gap.
        assert!(app.host().tick_count > 0);
    }

    #[test]
    fn resizing_relays_out_the_gamepad() {
        let mut app = app();
        let before = *app.tracker().layout();
        app.on_resize(PhysicalSize::new(1080, 2400));
        assert_ne!(*app.tracker().layout(), before);
        assert_eq!(
            *app.tracker().layout(),
            crate::input::HudLayout::new(1080, 2400)
        );
    }

    /// Phone portrait sizes, an unfolded one and a small one.
    const PORTRAIT: [(u32, u32); 4] = [(1060, 2376), (1080, 2400), (1344, 2992), (720, 1280)];

    #[test]
    fn a_game_in_portrait_is_drawn_whole_and_clear_of_the_gamepad() {
        for (w, h) in PORTRAIT {
            let layout = crate::input::HudLayout::new(w, h);
            let controls_top = [
                layout.dpad,
                layout.confirm,
                layout.cancel,
                layout.sub,
                layout.dash,
            ]
            .iter()
            .map(|c| c.y - c.radius)
            .fold(f64::MAX, f64::min);
            // A 4:3 and a 16:9 game.
            for (fw, fh) in [(640, 480), (1280, 720)] {
                for portrait in [PortraitPosition::Top, PortraitPosition::Center] {
                    let view = Viewport::for_mode(ScaleMode::AspectFit, portrait, fw, fh, w, h);
                    assert!(
                        view.x + view.width <= w && view.y + view.height <= h,
                        "{w}x{h}"
                    );
                    assert_eq!(view.width, w, "{w}x{h}: the game fills the width");
                    assert!(
                        f64::from(view.y + view.height) <= controls_top,
                        "{w}x{h}: {fw}x{fh} {portrait:?} reaches the gamepad"
                    );
                }
            }
        }
    }

    #[test]
    fn a_touch_on_the_game_in_portrait_lands_on_the_pixel_drawn_there() {
        for (w, h) in PORTRAIT {
            let mut app = app();
            app.on_resize(PhysicalSize::new(w, h));
            app.host.render();
            let view = game_view(&app);
            let fb = (
                app.host().framebuffer.width as i32,
                app.host().framebuffer.height as i32,
            );
            let top_left = app
                .map_point(f64::from(view.x) + 0.5, f64::from(view.y) + 0.5)
                .unwrap();
            assert!(
                top_left.inside && top_left.position == (0, 0),
                "{w}x{h}: {top_left:?}"
            );
            let bottom_right = app
                .map_point(
                    f64::from(view.x + view.width) - 0.5,
                    f64::from(view.y + view.height) - 0.5,
                )
                .unwrap();
            assert!(
                bottom_right.inside && bottom_right.position == (fb.0 - 1, fb.1 - 1),
                "{w}x{h}: {bottom_right:?}"
            );
            // Above and below the game is margin, not game.
            for y in [
                4.0,
                f64::from(view.y) - 4.0,
                f64::from(view.y + view.height) + 4.0,
            ] {
                assert!(
                    !app.map_point(f64::from(w) / 2.0, y).unwrap().inside,
                    "{w}x{h} y={y}"
                );
            }
            // A finger on the middle of the game clicks the middle of the game.
            let (x, y) = screen_of(
                &app,
                (f64::from(fb.0) / 2.0 - 0.5, f64::from(fb.1) / 2.0 - 0.5),
            );
            app.on_touch(1, TouchPhase::Started, x, y);
            tick(&mut app);
            assert!(app.host().input.mouse.left, "{w}x{h}");
            assert!(
                (app.host().input.mouse.x - fb.0 / 2).abs() <= 1
                    && (app.host().input.mouse.y - fb.1 / 2).abs() <= 1,
                "{w}x{h}: ({}, {})",
                app.host().input.mouse.x,
                app.host().input.mouse.y
            );
        }
    }

    #[test]
    fn rotating_a_running_game_keeps_the_game_and_the_fingers_held() {
        let mut app = rendered();
        let hidden = count_system_ui(&mut app);
        let confirm = app.tracker().layout().confirm;
        let (gx, gy) = screen_of(&app, GAME);
        app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
        app.on_touch(2, TouchPhase::Started, gx, gy);
        run_ticks(&mut app, 3);
        assert!(app.host().input.action && app.host().input.mouse.left);
        let ticks = app.host().tick_count;

        app.on_resize(PhysicalSize::new(H, W));
        assert!(!app.is_launcher(), "still the game");
        assert_eq!(app.screen, (H, W));
        assert_eq!(*app.tracker().layout(), crate::input::HudLayout::new(H, W));
        assert_eq!(hidden.get(), 1, "the system bars are hidden once");
        app.on_resize(PhysicalSize::new(H, W));
        assert_eq!(hidden.get(), 1, "and the echo changes nothing");
        run_ticks(&mut app, 3);
        assert!(app.host().tick_count >= ticks + 3, "the game kept running");
        assert!(app.host().input.action, "Confirm is still held");
        assert!(
            app.host().input.mouse.left,
            "the finger on the game is still down"
        );
        assert!(app.game_fingers.contains(&2));

        // The lifts that follow are still understood.
        app.on_touch(1, TouchPhase::Ended, confirm.x, confirm.y);
        app.on_touch(2, TouchPhase::Ended, gx, gy);
        run_ticks(&mut app, 2);
        assert!(!app.host().input.action && !app.host().input.mouse.left);

        // And back again: the original layout.
        app.on_resize(PhysicalSize::new(W, H));
        assert_eq!(*app.tracker().layout(), crate::input::HudLayout::new(W, H));
        assert_eq!(hidden.get(), 2);
    }

    #[test]
    fn the_host_uses_the_high_resolution_ui_and_interactive_input() {
        let mut app = app();
        assert!(app.host().interactive_text_input);
        app.host.render();
        let frame = app.host().presentation();
        assert_eq!((frame.width, frame.height), (640, 480));
    }

    /// A library of `count` games, each starting a synthetic game at 30 fps,
    /// except those titled `Game 1 broken`, which sorts between `Game 0` and `Game 2` as the library lists it.
    struct FakeLibrary {
        count: std::rc::Rc<std::cell::Cell<usize>>,
        started: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        scans: std::rc::Rc<std::cell::Cell<u32>>,
        /// Where added games go; none when the library takes no new game.
        import_dir: Option<std::path::PathBuf>,
        removed: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        /// How many times the library was asked to hide its files from the media scanner.
        hides: std::rc::Rc<std::cell::Cell<u32>>,
        /// Where the games' settings overrides are kept; none when the library keeps none.
        game_settings: Option<std::path::PathBuf>,
    }

    impl GameLibrary for FakeLibrary {
        fn scan(&mut self) -> Vec<wolf_host::sideload::GameDescriptor> {
            self.scans.set(self.scans.get() + 1);
            (0..self.count.get())
                .map(|index| wolf_host::sideload::GameDescriptor {
                    title: if index == 1 {
                        "Game 1 broken".to_owned()
                    } else {
                        format!("Game {index}")
                    },
                    slug: format!("game-{index}"),
                    icon: None,
                    source_path: std::path::PathBuf::from(format!("/games/{index}")),
                    is_archive: false,
                    engine_version: "WOLF RPG v3.50".to_owned(),
                    game_version: None,
                    is_installable: false,
                    is_favorite: false,
                })
                .collect()
        }

        fn start(&mut self, game: &wolf_host::sideload::GameDescriptor) -> Result<Session, String> {
            self.started.borrow_mut().push(game.slug.clone());
            if game.title == "Game 1 broken" {
                return Err("cannot read it".to_owned());
            }
            Ok(Session {
                host: EngineHost::new(AssetLoader::load_from(None)),
                fps: 30,
                audio: AudioControl::default(),
                soundfont: None,
            })
        }

        fn import_dir(&self) -> Option<std::path::PathBuf> {
            self.import_dir.clone()
        }

        fn settings_file(
            &self,
            game: &wolf_host::sideload::GameDescriptor,
        ) -> Option<std::path::PathBuf> {
            Some(
                self.game_settings
                    .as_ref()?
                    .join(format!("{}.ini", game.slug)),
            )
        }

        fn hide_from_media_scanner(&self) {
            self.hides.set(self.hides.get() + 1);
        }

        fn remove(&mut self, game: &wolf_host::sideload::GameDescriptor) -> Result<(), String> {
            self.removed.borrow_mut().push(game.slug.clone());
            self.count.set(self.count.get() - 1);
            Ok(())
        }
    }

    type Started = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

    fn launcher(count: usize) -> (MobileApp, Started, std::rc::Rc<std::cell::Cell<u32>>) {
        let started = Started::default();
        let scans = std::rc::Rc::default();
        let mut app = MobileApp::launcher(Box::new(FakeLibrary {
            count: std::rc::Rc::new(std::cell::Cell::new(count)),
            started: started.clone(),
            scans: std::rc::Rc::clone(&scans),
            import_dir: None,
            removed: Started::default(),
            hides: std::rc::Rc::default(),
            game_settings: None,
        }));
        app.on_resize(PhysicalSize::new(W, H));
        (app, started, scans)
    }

    /// The window pixel at the middle of `which` on the library screen.
    fn spot(app: &mut MobileApp, which: LauncherSpot) -> (f64, f64) {
        match &mut app.mode {
            Mode::Launcher(scene) => scene.spot(which),
            Mode::Game => panic!("the library is not showing"),
        }
    }

    /// Taps `which`. A shelf tile has no dots: its `CardMenu` spot is the tile's well, which is
    /// held until the action sheet is up and then let go, as a finger does.
    fn tap_spot(app: &mut MobileApp, which: LauncherSpot) {
        let at = spot(app, which);
        if let LauncherSpot::CardMenu(index) = which
            && spot(app, LauncherSpot::Card(index)).0 == at.0
        {
            hold_at(app, at);
            app.on_touch(1, TouchPhase::Ended, at.0, at.1);
            return;
        }
        tap_at(app, at);
    }

    /// Presses `at` and holds until the action sheet is up, the finger still down.
    fn hold_at(app: &mut MobileApp, at: (f64, f64)) {
        app.on_touch(1, TouchPhase::Started, at.0, at.1);
        // Slint's long press runs on the wall clock: tick until the sheet is up.
        let until = Instant::now() + Duration::from_secs(5);
        while !app.scene().unwrap().has_dialog() {
            assert!(Instant::now() < until, "no long press");
            tick(app);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn tap_card(app: &mut MobileApp, index: usize) {
        tap_spot(app, LauncherSpot::Card(index));
    }

    /// Presses card `index` and holds it past the long press: the action sheet is up and the
    /// finger is still down, at the returned place.
    fn hold_card(app: &mut MobileApp, index: usize) -> (f64, f64) {
        let at = spot(app, LauncherSpot::Card(index));
        hold_at(app, at);
        at
    }

    /// Long-presses card `index`, lets go and asks to remove the game: the question is up.
    fn ask_remove(app: &mut MobileApp, index: usize) {
        let at = hold_card(app, index);
        app.on_touch(1, TouchPhase::Ended, at.0, at.1);
        tap_spot(app, LauncherSpot::RemoveRow);
    }

    /// Runs the next `count` due ticks.
    fn run_ticks(app: &mut MobileApp, count: u32) {
        for _ in 0..count {
            tick(app);
        }
    }

    #[test]
    fn the_library_opens_listing_the_games_and_runs_nothing() {
        let (mut app, started, _) = launcher(3);
        assert!(app.is_launcher());
        assert_eq!(app.scene().unwrap().games().len(), 3);
        assert_eq!(app.scene().unwrap().size(), (W, H));
        let before = app.host().tick_count;
        let report = tick(&mut app);
        assert_eq!(report.ticks, 0);
        assert_eq!(app.host().tick_count, before);
        assert!(started.borrow().is_empty());
    }

    #[test]
    fn tapping_a_card_starts_that_game() {
        let (mut app, started, _) = launcher(3);
        tap_card(&mut app, 2);
        assert!(!app.is_launcher());
        assert_eq!(*started.borrow(), ["game-2"]);
        // The game ticks at its own rate and has the touch controls.
        assert_eq!(app.fps, 30);
        assert!(app.host().interactive_text_input);
        let before = app.host().tick_count;
        assert_eq!(tick(&mut app).ticks, 1);
        assert!(app.host().tick_count > before);
    }

    #[test]
    fn a_game_that_will_not_start_leaves_the_library_up_with_the_reason() {
        let (mut app, started, _) = launcher(3);
        tap_card(&mut app, 1);
        assert!(app.is_launcher());
        assert_eq!(*started.borrow(), ["game-1"]);
        assert_eq!(
            app.scene().unwrap().message(),
            Some("Game 1 broken: cannot read it")
        );
        // Another game still starts.
        tap_card(&mut app, 0);
        assert!(!app.is_launcher());
    }

    #[test]
    fn sliding_scrolls_the_library_without_starting_a_game() {
        let (mut app, started, _) = launcher(12);
        let (x, y) = spot(&mut app, LauncherSpot::Card(1));
        app.on_touch(1, TouchPhase::Started, x, y);
        app.on_touch(1, TouchPhase::Moved, x, y - 100.0);
        app.on_touch(1, TouchPhase::Moved, x, y - 400.0);
        app.on_touch(1, TouchPhase::Ended, x, y - 400.0);
        assert!(app.is_launcher());
        assert!(started.borrow().is_empty());
        let (_, moved) = spot(&mut app, LauncherSpot::Card(1));
        assert!(
            moved < y,
            "the cards followed the finger: {moved} against {y}"
        );
    }

    #[test]
    fn the_search_field_takes_the_keyboard_and_filters_the_cards() {
        let (mut app, started, _) = launcher(6);
        assert!(!app.scene().unwrap().wants_text_input());
        tap_spot(&mut app, LauncherSpot::Search);
        assert!(app.scene().unwrap().wants_text_input());
        // The soft keyboard commits text; a newline is its Done key and types nothing.
        app.on_ime_commit("2\n".to_owned());
        assert_eq!(app.scene().unwrap().shown_games(), [2]);
        let backspace = Key::Named(NamedKey::Backspace);
        app.on_key(&backspace, None, ElementState::Pressed, false);
        assert_eq!(app.scene().unwrap().shown_games(), [0, 1, 2, 3, 4, 5]);
        // A hardware keyboard types too, and its Enter or Shift types nothing.
        let three = Key::Character("3".into());
        app.on_key(&three, Some("3"), ElementState::Pressed, false);
        app.on_key(
            &Key::Named(NamedKey::Shift),
            None,
            ElementState::Pressed,
            false,
        );
        assert_eq!(app.scene().unwrap().shown_games(), [3]);
        assert!(started.borrow().is_empty());
        // A card of the filtered list is the game it names.
        tap_card(&mut app, 0);
        assert_eq!(*started.borrow(), ["game-3"]);
    }

    #[test]
    fn text_typed_while_the_search_is_not_focused_goes_nowhere() {
        let (mut app, ..) = launcher(6);
        app.on_ime_commit("zzz".to_owned());
        app.on_key(
            &Key::Character("z".into()),
            Some("z"),
            ElementState::Pressed,
            false,
        );
        assert_eq!(app.scene().unwrap().shown_games(), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn back_on_the_library_ends_the_app() {
        let (mut app, _, _) = launcher(2);
        assert!(!app.exit_requested());
        app.on_key(&back(), None, ElementState::Released, false);
        assert!(!app.exit_requested());
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(app.exit_requested());
    }

    #[test]
    fn exit_game_in_the_library_app_returns_to_the_rescanned_library() {
        let (mut app, _, scans) = launcher(3);
        tap_card(&mut app, 0);
        assert!(!app.is_launcher());
        app.host.should_exit = true;
        tick(&mut app);
        assert!(app.is_launcher());
        assert!(!app.exit_requested());
        assert!(!app.wants_exit());
        assert_eq!(scans.get(), 2);
        assert_eq!(app.scene().unwrap().games().len(), 3);
    }

    #[test]
    fn exit_game_in_a_one_game_app_ends_the_app() {
        let mut single = app();
        assert!(!single.wants_exit());
        single.host.should_exit = true;
        tick(&mut single);
        assert!(!single.is_launcher());
        assert!(single.wants_exit());
    }

    #[test]
    fn leaving_a_game_and_starting_another_works_twice_in_a_row() {
        let (mut app, started, _) = launcher(3);
        for index in [0, 2] {
            tap_card(&mut app, index);
            assert!(!app.is_launcher());
            app.host.should_exit = true;
            tick(&mut app);
            assert!(app.is_launcher());
            assert!(!app.wants_exit());
        }
        assert_eq!(*started.borrow(), ["game-0", "game-2"]);
        // Back on the bare list is what leaves the app.
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(app.wants_exit());
    }

    fn pad_key(code: u32) -> Key {
        Key::Unidentified(NativeKey::Android(code))
    }

    #[test]
    fn the_library_reads_a_controller_as_the_issue_lays_it_out() {
        let nav = |key: Key| launcher_key(&key, false);
        assert_eq!(
            nav(Key::Named(NamedKey::ArrowLeft)),
            Some(LauncherKey::Focus(-1, 0))
        );
        assert_eq!(
            nav(Key::Named(NamedKey::ArrowDown)),
            Some(LauncherKey::Focus(0, 1))
        );
        assert_eq!(nav(pad_key(pad::A)), Some(LauncherKey::Confirm));
        assert_eq!(nav(pad_key(pad::B)), Some(LauncherKey::Cancel));
        assert_eq!(nav(pad_key(pad::X)), Some(LauncherKey::Search));
        assert_eq!(nav(pad_key(pad::Y)), Some(LauncherKey::Details));
        assert_eq!(nav(pad_key(pad::SELECT)), Some(LauncherKey::Layout));
        assert_eq!(nav(pad_key(pad::L1)), Some(LauncherKey::Sort(false)));
        assert_eq!(nav(pad_key(pad::R1)), Some(LauncherKey::Sort(true)));
        assert_eq!(nav(Key::Character("q".into())), None);
        // The Nintendo layout swaps A and B.
        assert_eq!(
            launcher_key(&pad_key(pad::B), true),
            Some(LauncherKey::Confirm)
        );
        assert_eq!(
            launcher_key(&pad_key(pad::A), true),
            Some(LauncherKey::Cancel)
        );
    }

    #[test]
    fn the_settings_drawer_reads_the_pad_and_the_shoulders() {
        let nav = |key: Key| settings_nav(&key, false);
        assert_eq!(nav(Key::Named(NamedKey::ArrowUp)), Some(SettingsNav::Up));
        assert_eq!(nav(pad_key(pad::A)), Some(SettingsNav::Confirm));
        assert_eq!(nav(pad_key(pad::B)), Some(SettingsNav::Back));
        assert_eq!(nav(pad_key(pad::L1)), Some(SettingsNav::PrevTab));
        assert_eq!(nav(pad_key(pad::R1)), Some(SettingsNav::NextTab));
        assert_eq!(nav(pad_key(pad::SELECT)), Some(SettingsNav::ResetDefaults));
        assert_eq!(nav(pad_key(pad::X)), None);
        assert_eq!(
            settings_nav(&pad_key(pad::B), true),
            Some(SettingsNav::Confirm)
        );
        assert_eq!(
            settings_nav(&pad_key(pad::A), true),
            Some(SettingsNav::Back)
        );
    }

    #[test]
    fn the_controller_dpad_moves_the_library_the_settings_and_the_hints() {
        let launcher = |code: u32, swapped: bool| launcher_key(&pad_key(code), swapped);
        let settings = |code: u32, swapped: bool| settings_nav(&pad_key(code), swapped);
        for swapped in [false, true] {
            assert_eq!(
                launcher(pad::DPAD_UP, swapped),
                Some(LauncherKey::Focus(0, -1))
            );
            assert_eq!(
                launcher(pad::DPAD_DOWN, swapped),
                Some(LauncherKey::Focus(0, 1))
            );
            assert_eq!(
                launcher(pad::DPAD_LEFT, swapped),
                Some(LauncherKey::Focus(-1, 0))
            );
            assert_eq!(
                launcher(pad::DPAD_RIGHT, swapped),
                Some(LauncherKey::Focus(1, 0))
            );
            // The centre confirms whichever face button does.
            assert_eq!(
                launcher(pad::DPAD_CENTER, swapped),
                Some(LauncherKey::Confirm)
            );
            assert_eq!(settings(pad::DPAD_UP, swapped), Some(SettingsNav::Up));
            assert_eq!(settings(pad::DPAD_DOWN, swapped), Some(SettingsNav::Down));
            assert_eq!(settings(pad::DPAD_LEFT, swapped), Some(SettingsNav::Left));
            assert_eq!(settings(pad::DPAD_RIGHT, swapped), Some(SettingsNav::Right));
            assert_eq!(
                settings(pad::DPAD_CENTER, swapped),
                Some(SettingsNav::Confirm)
            );
        }
        // Pressing the D-pad is a controller in hand; the codes beside it are not.
        for code in pad::DPAD_UP..=pad::DPAD_CENTER {
            assert_eq!(
                hint_mode_for(&pad_key(code)),
                Some(InputHintMode::Controller),
                "code {code}"
            );
        }
        assert_eq!(hint_mode_for(&pad_key(pad::DPAD_UP - 1)), None);
        assert_eq!(hint_mode_for(&pad_key(pad::DPAD_CENTER + 1)), None);
        assert_eq!(
            hint_mode_for(&Key::Named(NamedKey::ArrowUp)),
            Some(InputHintMode::Keyboard)
        );
    }

    #[test]
    fn a_stick_is_a_move_of_a_finger_the_screen_never_saw_land() {
        // A move of a finger that never landed, inside the unit square: a stick.
        assert_eq!(
            stick_event(None, TouchPhase::Moved, 0.5, -0.25),
            Some((0.5, -0.25))
        );
        // A real finger moving a little is not.
        assert_eq!(
            stick_event(Some((640.0, 360.0)), TouchPhase::Moved, 642.0, 361.0),
            None
        );
        // A finger known at a pixel that jumps into the unit square is the stick, which shares
        // its id.
        assert_eq!(
            stick_event(Some((640.0, 360.0)), TouchPhase::Moved, 1.0, 0.0),
            Some((1.0, 0.0))
        );
        assert_eq!(stick_event(None, TouchPhase::Moved, 640.0, 360.0), None);
        // The stick let go.
        assert_eq!(
            stick_event(None, TouchPhase::Ended, 0.0, 0.0),
            Some((0.0, 0.0))
        );
        assert_eq!(
            stick_event(Some((10.0, 10.0)), TouchPhase::Ended, 10.0, 10.0),
            None
        );
    }

    /// The library of [`FakeLibrary`] with a folder to keep what it finds of the controls in, and
    /// the files of a real game to scan (none when the checkout has none).
    struct ControlsLibrary {
        inner: FakeLibrary,
        cache: std::path::PathBuf,
        data: Option<std::path::PathBuf>,
        /// How many times the scan was asked for the files.
        scans_asked: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl GameLibrary for ControlsLibrary {
        fn scan(&mut self) -> Vec<wolf_host::sideload::GameDescriptor> {
            self.inner.scan()
        }

        fn start(&mut self, game: &wolf_host::sideload::GameDescriptor) -> Result<Session, String> {
            self.inner.start(game)
        }

        fn controls_cache(&self) -> Option<wolf_host::game_controls::ControlsCache> {
            Some(wolf_host::game_controls::ControlsCache::new(&self.cache))
        }

        fn scan_files(
            &self,
            _game: &wolf_host::sideload::GameDescriptor,
        ) -> Option<Rc<dyn GameFiles>> {
            self.scans_asked.set(self.scans_asked.get() + 1);
            self.data
                .as_ref()
                .map(|data| wolf_host::open_dir_files(data))
        }
    }

    fn controls_app(
        name: &str,
        data: Option<std::path::PathBuf>,
    ) -> (
        MobileApp,
        std::path::PathBuf,
        std::rc::Rc<std::cell::Cell<u32>>,
    ) {
        let cache = std::env::temp_dir().join(format!(
            "easywolf-app-controls-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&cache);
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut app = MobileApp::launcher(Box::new(ControlsLibrary {
            inner: FakeLibrary {
                count: std::rc::Rc::new(std::cell::Cell::new(3)),
                started: Started::default(),
                scans: std::rc::Rc::default(),
                import_dir: None,
                removed: Started::default(),
                hides: std::rc::Rc::default(),
                game_settings: None,
            },
            cache: cache.clone(),
            data,
            scans_asked: std::rc::Rc::clone(&asked),
        }));
        app.on_resize(PhysicalSize::new(W, H));
        (app, cache, asked)
    }

    fn real_game_data() -> Option<std::path::PathBuf> {
        let data =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/v300_utf8/Data");
        data.is_dir().then_some(data)
    }

    #[test]
    fn a_game_is_scanned_while_it_plays_and_the_pad_follows_what_it_reads() {
        let Some(data) = real_game_data() else {
            eprintln!("skipped: the UTF-8 3.x game is not in .targets");
            return;
        };
        let (mut app, cache, asked) = controls_app("scan", Some(data));
        tap_card(&mut app, 0);
        assert!(!app.is_launcher());
        assert_eq!(asked.get(), 1);
        assert_eq!(
            app.tracker().mode(),
            PadMode::Classic,
            "every button until the scan is done"
        );
        let mut frames = 0;
        while app.controls_scan.is_some() {
            frames += 1;
            assert!(frames < 100_000, "the scan must end");
            tick(&mut app);
        }
        let found = app.controls_found.get("game-0").copied().expect("found");
        assert_eq!(app.tracker().mode(), PadMode::of(&found));
        assert_eq!(
            wolf_host::game_controls::ControlsCache::new(&cache).load("game-0"),
            Some(found),
            "kept for the next start"
        );
        // Another start of the same game is not scanned again, and the pad is right at once.
        app.show_library();
        assert!(app.controls_scan.is_none());
        tap_card(&mut app, 0);
        assert_eq!(asked.get(), 1, "the files were not asked for again");
        assert_eq!(app.tracker().mode(), PadMode::of(&found));
        // A game never scanned starts with every button.
        app.show_library();
        tap_card(&mut app, 2);
        assert_eq!(app.tracker().mode(), PadMode::Classic);
        assert_eq!(asked.get(), 2);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_game_with_nothing_to_scan_keeps_every_button_and_is_dropped_from_the_scan() {
        let (mut app, cache, asked) = controls_app("empty", None);
        tap_card(&mut app, 0);
        assert!(!app.is_launcher());
        assert_eq!(asked.get(), 1);
        assert!(app.controls_scan.is_none(), "no files: no scan");
        assert_eq!(app.tracker().mode(), PadMode::Classic);
        tick(&mut app);
        assert!(app.controls_found.is_empty());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn leaving_a_game_drops_its_scan() {
        let Some(data) = real_game_data() else {
            eprintln!("skipped: the UTF-8 3.x game is not in .targets");
            return;
        };
        let (mut app, cache, _) = controls_app("leave", Some(data));
        tap_card(&mut app, 0);
        assert!(app.controls_scan.is_some());
        app.show_library();
        assert!(app.controls_scan.is_none());
        assert!(app.controls_found.is_empty());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn the_library_hints_at_keys_only_after_a_key_and_at_a_controller_after_its_button() {
        let (mut app, _, _) = launcher(2);
        let hints = |app: &MobileApp| app.scene().unwrap().input_hint_mode();
        assert_eq!(hints(&app), InputHintMode::Touch, "a phone starts bare");
        // The system's keys are no keyboard.
        for key in [
            NamedKey::AudioVolumeUp,
            NamedKey::AudioVolumeDown,
            NamedKey::AudioVolumeMute,
        ] {
            app.on_key(&Key::Named(key), None, ElementState::Pressed, false);
            assert_eq!(hints(&app), InputHintMode::Touch, "{key:?}");
        }
        // A release is no press.
        app.on_key(
            &Key::Named(NamedKey::Tab),
            None,
            ElementState::Released,
            false,
        );
        assert_eq!(hints(&app), InputHintMode::Touch);
        // A key of a keyboard.
        app.on_key(
            &Key::Named(NamedKey::Tab),
            None,
            ElementState::Pressed,
            false,
        );
        assert_eq!(hints(&app), InputHintMode::Keyboard);
        // A touch takes the hints down again.
        tap_card(&mut app, 0);
        let (mut app, _, _) = launcher(2);
        app.on_key(
            &Key::Named(NamedKey::F2),
            None,
            ElementState::Pressed,
            false,
        );
        assert_eq!(hints(&app), InputHintMode::Keyboard);
        let at = spot(&mut app, LauncherSpot::Settings);
        app.on_touch(1, TouchPhase::Started, at.0, at.1);
        assert_eq!(hints(&app), InputHintMode::Touch);
        app.on_touch(1, TouchPhase::Ended, at.0, at.1);
        // A button of a controller, which Android reports as an unidentified key with its code
        // (Select, which only switches the layout: A would start the focused game).
        let select = Key::Unidentified(NativeKey::Android(109));
        app.on_key(&select, None, ElementState::Pressed, false);
        assert_eq!(hints(&app), InputHintMode::Controller);
        // And a key of a keyboard after it.
        app.on_key(
            &Key::Character("/".into()),
            Some("/"),
            ElementState::Pressed,
            false,
        );
        assert_eq!(hints(&app), InputHintMode::Keyboard);
    }

    #[test]
    fn back_on_a_games_title_menu_returns_to_a_rescanned_library() {
        let (mut app, _, scans) = launcher(3);
        tap_card(&mut app, 0);
        assert_eq!(scans.get(), 1);
        // Mid-game Back opens the settings.
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!app.is_launcher());
        assert!(app.session.is_open());
        app.on_key(&back(), None, ElementState::Released, false);
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!app.session.is_open(), "the second Back closes them");
        app.on_key(&back(), None, ElementState::Released, false);
        // With the title menu up and nothing played it leaves the game.
        app.title.choosing = true;
        app.title.answered = false;
        app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(app.is_launcher());
        assert_eq!(scans.get(), 2);
        assert_eq!(app.scene().unwrap().games().len(), 3);
        // The running engine is gone: a placeholder stands in.
        assert_eq!(app.host().tick_count, 0);
    }

    #[test]
    fn back_opens_the_settings_once_the_game_is_being_played() {
        let (mut played, _, scans) = launcher(2);
        tap_card(&mut played, 0);
        for (choosing, answered) in [(false, false), (true, true), (false, true)] {
            played.title.choosing = choosing;
            played.title.answered = answered;
            played.on_key(&back(), None, ElementState::Pressed, false);
            assert!(
                !played.is_launcher(),
                "choosing {choosing}, answered {answered}"
            );
            played.on_key(&back(), None, ElementState::Released, false);
        }
        assert_eq!(scans.get(), 1);
        // A game that did not come from a library has nowhere to return to.
        let mut single = app();
        single.title.choosing = true;
        single.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!single.is_launcher());
        assert!(single.session.is_open());
    }

    #[test]
    fn the_title_watch_follows_the_game_being_played() {
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let mut watch = TitleWatch::of(&host);
        assert!(!watch.at_title());
        watch.choosing = true;
        assert!(watch.at_title());
        // The menu closing with a choice answered ends the title.
        watch.observe(&host);
        assert!(watch.answered && !watch.at_title());

        // Walking away from where the game began does too...
        let mut watch = TitleWatch::of(&host);
        host.player.tile_x += 1;
        watch.observe(&host);
        assert!(watch.answered);

        // ...until the game goes back to its title (command 174).
        host.return_to_title();
        watch.observe(&host);
        assert!(!watch.answered);
        assert_eq!(watch.title_returns, 1);
    }

    #[test]
    fn two_fingers_resting_on_the_game_return_to_the_library() {
        let (mut app, _, scans) = launcher(2);
        tap_card(&mut app, 0);
        let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 3.0);
        app.on_touch(1, TouchPhase::Started, x, y);
        // One finger is just a finger.
        run_ticks(&mut app, 90);
        assert!(!app.is_launcher());
        app.on_touch(2, TouchPhase::Started, x + 100.0, y);
        // Two seconds of a 30 tick-a-second game are 60 ticks.
        run_ticks(&mut app, 59);
        assert!(!app.is_launcher());
        run_ticks(&mut app, 1);
        assert!(app.is_launcher());
        assert_eq!(scans.get(), 2);
        // The fingers that were down do not touch the library's cards.
        assert!(app.scene().is_some_and(|scene| scene.games().len() == 2));
    }

    #[test]
    fn lifting_a_finger_restarts_the_long_press() {
        let (mut app, _, _) = launcher(2);
        tap_card(&mut app, 0);
        let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 3.0);
        app.on_touch(1, TouchPhase::Started, x, y);
        app.on_touch(2, TouchPhase::Started, x + 100.0, y);
        run_ticks(&mut app, 50);
        app.on_touch(2, TouchPhase::Ended, x + 100.0, y);
        run_ticks(&mut app, 10);
        app.on_touch(2, TouchPhase::Started, x + 100.0, y);
        run_ticks(&mut app, 50);
        assert!(!app.is_launcher(), "the count started over");
        run_ticks(&mut app, 10);
        assert!(app.is_launcher());
    }

    #[test]
    fn a_thumb_on_the_dpad_and_another_on_a_button_is_just_playing() {
        let (mut app, _, _) = launcher(2);
        tap_card(&mut app, 0);
        let layout = *app.tracker().layout();
        app.on_touch(1, TouchPhase::Started, layout.dpad.x, layout.dpad.y);
        app.on_touch(2, TouchPhase::Started, layout.confirm.x, layout.confirm.y);
        run_ticks(&mut app, 300);
        assert!(!app.is_launcher());
    }

    // --- adding and removing games -----------------------------------------------------------

    use crate::picker::fake::FakePicker;
    use crate::picker::{Picked, PickedKind};

    /// A temp folder to import into, removed on drop.
    struct Dest(std::path::PathBuf);

    impl Dest {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-app-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn entries(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Dest {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn game_dat() -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap()
    }

    fn picked(kind: PickedKind, name: &str) -> Picked {
        Picked {
            kind,
            uri: "content://picked".into(),
            name: name.into(),
        }
    }

    fn files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("Fixture Game/Data/BasicData/Game.dat".into(), game_dat()),
            ("Fixture Game/Data/MapData/a.mps".into(), b"map".to_vec()),
            ("Fixture Game/readme.txt".into(), b"read me".to_vec()),
        ]
    }

    struct Rig {
        app: MobileApp,
        scans: std::rc::Rc<std::cell::Cell<u32>>,
        removed: Started,
        count: std::rc::Rc<std::cell::Cell<usize>>,
        hides: std::rc::Rc<std::cell::Cell<u32>>,
    }

    fn rig(count: usize, picker: Option<Arc<FakePicker>>, dest: Option<&Dest>) -> Rig {
        let scans = std::rc::Rc::<std::cell::Cell<u32>>::default();
        let removed = Started::default();
        let count = std::rc::Rc::new(std::cell::Cell::new(count));
        let hides = std::rc::Rc::<std::cell::Cell<u32>>::default();
        let mut app = MobileApp::launcher(Box::new(FakeLibrary {
            count: count.clone(),
            started: Started::default(),
            scans: scans.clone(),
            import_dir: dest.map(|d| d.0.clone()),
            removed: removed.clone(),
            hides: hides.clone(),
            game_settings: dest.map(|d| d.0.join("GameSettings")),
        }));
        if let Some(picker) = picker {
            app.set_picker(picker);
        }
        app.on_resize(PhysicalSize::new(W, H));
        Rig {
            app,
            scans,
            removed,
            count,
            hides,
        }
    }

    fn tap_at(app: &mut MobileApp, (x, y): (f64, f64)) {
        app.on_touch(1, TouchPhase::Started, x, y);
        app.on_touch(1, TouchPhase::Ended, x, y);
    }

    fn tap_add(app: &mut MobileApp) {
        tap_spot(app, LauncherSpot::Add);
    }

    /// Ticks until `done` holds, at most for twenty seconds.
    fn tick_until(app: &mut MobileApp, done: impl Fn(&MobileApp) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !done(app) {
            assert!(Instant::now() < until, "gave up waiting");
            tick(app);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A library over the real folder `dest/Games`, with a `Fixture Game.7z` the player put there
    /// by hand and a picker that reads that archive.
    fn hand_placed_archive_rig(dest: &Dest) -> (Rig, std::path::PathBuf, Arc<FakePicker>) {
        use crate::location::AppFolders;
        let files: Vec<(String, Vec<u8>)> = vec![
            ("Fixture Game/Data/BasicData/Game.dat".into(), game_dat()),
            ("Fixture Game/Data/MapData/a.mps".into(), b"map".to_vec()),
            ("Fixture Game/Game.exe".into(), b"MZ".to_vec()),
        ];
        let bytes = wolf_host::archive_fixtures::sevenz(&files, true);
        let games = dest.0.join("Games");
        std::fs::create_dir_all(&games).unwrap();
        let archive = games.join("Fixture Game.7z");
        std::fs::write(&archive, &bytes).unwrap();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(picked(PickedKind::File, "Fixture Game.7z"), &bytes)
        });
        let mut app = MobileApp::launcher(Box::new(crate::library::DiskLibrary {
            location: Box::new(AppFolders::new(Some(dest.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: Some(dest.0.join("internal")),
            with_audio: false,
            registry: std::rc::Rc::default(),
            soundfonts: crate::midi::SoundFontPlan::default(),
            patches: None,
        }));
        app.set_picker(picker.clone());
        app.on_resize(PhysicalSize::new(W, H));
        let rig = Rig {
            app,
            scans: std::rc::Rc::default(),
            removed: Started::default(),
            count: std::rc::Rc::default(),
            hides: std::rc::Rc::default(),
        };
        (rig, archive, picker)
    }

    fn installed(app: &MobileApp) -> Vec<(String, bool)> {
        app.scene()
            .unwrap()
            .games()
            .iter()
            .map(|game| (game.slug.clone(), game.is_installable))
            .collect()
    }

    /// Taps the installable card and its "Install Game", and waits for the import to end.
    fn install_the_only_card(app: &mut MobileApp) {
        tap_card(app, 0);
        tap_spot(app, LauncherSpot::Play);
        tick(app);
        assert!(app.import.is_some(), "the archive is being unpacked");
        tick_until(app, |app| app.import.is_none());
    }

    #[test]
    fn installing_a_hand_placed_archive_unpacks_it_and_asks_to_delete_it() {
        let dest = Dest::new();
        let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
        rig.app.refresh_games();
        assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), true)]);
        install_the_only_card(&mut rig.app);
        // The unpacked folder replaces the card, and the archive is still there.
        assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
        assert!(
            dest.0
                .join("Games/fixture-game/Data/BasicData/Game.dat")
                .is_file()
        );
        assert!(archive.is_file());
        let scene = rig.app.scene().unwrap();
        assert!(scene.has_dialog(), "the question about the archive is up");
        assert!(
            scene
                .dialog_text_for_test()
                .contains("is installed and ready to play")
        );
    }

    #[test]
    fn deleting_the_original_archive_keeps_the_installed_game() {
        let dest = Dest::new();
        let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
        rig.app.refresh_games();
        install_the_only_card(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::DeleteArchive);
        tick(&mut rig.app);
        assert!(!archive.exists(), "the archive is deleted");
        assert!(!rig.app.scene().unwrap().has_dialog());
        assert!(
            dest.0
                .join("Games/fixture-game/Data/BasicData/Game.dat")
                .is_file()
        );
        assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
    }

    #[test]
    fn starting_an_installable_card_installs_it_instead_of_failing_to_play() {
        let dest = Dest::new();
        let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
        rig.app.refresh_games();
        rig.app.start_game(0);
        assert!(
            rig.app.import.is_some(),
            "a controller's Confirm installs it"
        );
        assert!(rig.app.scene().unwrap().message().is_none());
        tick_until(&mut rig.app, |app| app.import.is_none());
        assert!(archive.is_file());
        assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
    }

    #[test]
    fn keeping_the_original_archive_leaves_it_and_it_does_not_come_back_as_a_card() {
        let dest = Dest::new();
        let (mut rig, archive, _picker) = hand_placed_archive_rig(&dest);
        rig.app.refresh_games();
        install_the_only_card(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::KeepArchive);
        tick(&mut rig.app);
        assert!(archive.is_file());
        assert!(!rig.app.scene().unwrap().has_dialog());
        rig.app.refresh_games();
        assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), false)]);
    }

    #[test]
    fn a_cancelled_install_asks_nothing_and_keeps_the_card() {
        let dest = Dest::new();
        let (mut rig, archive, picker) = hand_placed_archive_rig(&dest);
        rig.app.refresh_games();
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        tap_card(&mut rig.app, 0);
        tap_spot(&mut rig.app, LauncherSpot::Play);
        tick(&mut rig.app);
        assert!(rig.app.import.is_some());
        rig.app.import.as_ref().unwrap().cancel();
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.import.is_none());
        assert!(archive.is_file());
        assert!(!rig.app.scene().unwrap().has_dialog());
        assert_eq!(installed(&rig.app), [("fixture-game".to_owned(), true)]);
    }

    #[test]
    fn add_game_is_reachable_with_an_empty_library_and_opens_the_picker() {
        let picker = Arc::new(FakePicker::default());
        let mut rig = rig(0, Some(picker.clone()), None);
        tap_add(&mut rig.app);
        assert!(rig.app.scene().unwrap().has_dialog());
        assert!(
            picker.shown.lock().unwrap().is_empty(),
            "the menu comes first"
        );
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        assert_eq!(*picker.shown.lock().unwrap(), ["folder"]);

        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFile);
        assert_eq!(*picker.shown.lock().unwrap(), ["folder", "file"]);
    }

    #[test]
    fn a_picked_folder_is_imported_with_progress_and_the_library_is_rescanned() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        let mut rig = rig(1, Some(picker.clone()), Some(&dest));
        let scans_before = rig.scans.get();
        let hides_before = rig.hides.get();
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        // The picker is open; nothing is copied before its answer is taken.
        assert!(rig.app.import.is_none());
        assert!(dest.entries().is_empty());
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.message().is_some())
        });
        assert_eq!(
            dest.entries(),
            ["fixture-game"],
            "no staging folder is left"
        );
        assert!(dest.0.join("fixture-game/Data/MapData/a.mps").is_file());
        assert!(!dest.0.join("fixture-game/readme.txt").exists());
        let scene = rig.app.scene().unwrap();
        assert_eq!(scene.message(), Some("Added fixture-game"));
        assert!(rig.scans.get() > scans_before, "the library was rescanned");
        assert!(
            rig.hides.get() > hides_before,
            "the import re-checks the media scanner marker"
        );
    }

    #[test]
    fn a_picked_zip_is_unpacked_to_a_game_folder_and_a_second_pick_is_already_added() {
        let dest = Dest::new();
        let archive = wolf_host::sideload::test_support::zip(&[
            (b"Fixture Game/Data/BasicData/Game.dat", &game_dat(), true),
            (b"Fixture Game/Data/MapData/a.mps", b"map", false),
            (b"Fixture Game/readme.txt", b"read me", true),
        ]);
        for round in 0..2 {
            let picker = Arc::new(FakePicker::answering_zip(
                picked(PickedKind::File, "Fixture Game.zip"),
                &archive,
            ));
            let mut rig = rig(0, Some(picker), Some(&dest));
            tap_add(&mut rig.app);
            tap_spot(&mut rig.app, LauncherSpot::AddFile);
            tick_until(&mut rig.app, |app| {
                app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
            });
            let message = rig.app.scene().unwrap().message().unwrap().to_owned();
            // The folder, and no archive next to it, whether the pick was added or refused.
            assert_eq!(dest.entries(), ["fixture-game"]);
            if round == 0 {
                assert_eq!(message, "Added fixture-game");
                assert!(dest.0.join("fixture-game/Data/MapData/a.mps").is_file());
                assert!(!dest.0.join("fixture-game/readme.txt").exists());
            } else {
                assert_eq!(
                    message,
                    "\"fixture-game\" is already added. Remove it first."
                );
            }
        }
    }

    #[test]
    fn the_import_dialog_shows_while_the_copy_runs_and_back_cancels_it() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.is_importing())
        });
        // Back asks to stop the copy instead of leaving the app.
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!rig.app.exit_requested());
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.import.is_none());
        assert!(!rig.app.scene().unwrap().is_importing());
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some("Adding the game was cancelled.")
        );
        assert_eq!(
            dest.entries(),
            Vec::<String>::new(),
            "the partial copy is gone"
        );
    }

    #[test]
    fn the_cancel_button_stops_the_import_too() {
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.is_importing())
        });
        tap_spot(&mut rig.app, LauncherSpot::CancelImport);
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.import.is_none());
        assert_eq!(dest.entries(), Vec::<String>::new());
    }

    #[test]
    fn a_game_that_cannot_be_added_says_why() {
        let dest = Dest::new();
        // No game in the folder.
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Docs"),
            vec![("Docs/readme.txt".into(), b"x".to_vec())],
        ));
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| {
            app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
        });
        let message = rig.app.scene().unwrap().message().unwrap().to_owned();
        assert!(message.contains("game's own folder"), "{message}");
        assert_eq!(dest.entries(), Vec::<String>::new());

        // A protected one is refused in the refusal's words.
        *picker.answer.lock().unwrap() = Some(picked(PickedKind::Folder, "Pro"));
        let protected = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Pro"),
            vec![
                ("Pro/GamePro.exe".into(), b"MZ".to_vec()),
                ("Pro/Data.bin".into(), b"x".to_vec()),
            ],
        ));
        let mut rig = self::rig(0, Some(protected), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFolder);
        tick_until(&mut rig.app, |app| {
            app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
        });
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some(wolf_host::Refusal::Protected.to_string().as_str())
        );
    }

    #[test]
    fn a_pick_that_is_not_a_game_file_or_was_backed_out_of_says_so_or_nothing() {
        for (kind, expected) in [
            (PickedKind::Rejected, Some(".zip")),
            (PickedKind::Error, Some("could not be opened")),
            (PickedKind::Cancelled, None),
        ] {
            let dest = Dest::new();
            let picker = Arc::new(FakePicker::answering(picked(kind, ""), Vec::new()));
            let mut rig = rig(0, Some(picker), Some(&dest));
            tap_add(&mut rig.app);
            tap_spot(&mut rig.app, LauncherSpot::AddFile);
            tick(&mut rig.app);
            assert!(rig.app.import.is_none());
            let message = rig.app.scene().unwrap().message();
            match expected {
                Some(text) => assert!(message.is_some_and(|m| m.contains(text)), "{kind:?}"),
                None => assert_eq!(message, None),
            }
        }
    }

    #[test]
    fn without_a_picker_or_a_folder_the_player_is_told() {
        let mut no_picker = rig(0, None, None);
        tap_add(&mut no_picker.app);
        tap_spot(&mut no_picker.app, LauncherSpot::AddFolder);
        assert!(no_picker.app.scene().unwrap().message().is_some());

        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Folder, "Fixture Game"),
            files(),
        ));
        let mut no_folder = rig(0, Some(picker), None);
        tap_add(&mut no_folder.app);
        tap_spot(&mut no_folder.app, LauncherSpot::AddFolder);
        tick(&mut no_folder.app);
        assert!(no_folder.app.import.is_none());
        assert!(no_folder.app.scene().unwrap().message().is_some());
    }

    #[test]
    fn a_long_press_then_remove_deletes_the_game_and_keeps_its_saves() {
        let mut rig = rig(3, None, None);
        let at = hold_card(&mut rig.app, 2);
        assert!(rig.app.scene().unwrap().has_dialog(), "the action sheet");
        rig.app.on_touch(1, TouchPhase::Ended, at.0, at.1);
        assert!(
            rig.app.is_launcher(),
            "holding is not tapping: nothing started"
        );
        tap_spot(&mut rig.app, LauncherSpot::RemoveRow);
        assert!(
            rig.removed.borrow().is_empty(),
            "nothing is deleted before the answer"
        );
        tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
        assert_eq!(*rig.removed.borrow(), ["game-2"]);
        assert_eq!(rig.app.scene().unwrap().games().len(), 2);
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some("Removed Game 2. Its saves are kept.")
        );
        assert!(rig.scans.get() >= 2);
    }

    #[test]
    fn the_dots_of_a_list_row_open_the_same_action_sheet_without_a_long_press() {
        let (mut app, started, _) = launcher(3);
        tap_spot(&mut app, LauncherSpot::LayoutToggle);
        tap_spot(&mut app, LauncherSpot::CardMenu(2));
        assert!(app.scene().unwrap().has_dialog());
        assert!(app.is_launcher());
        tap_spot(&mut app, LauncherSpot::Play);
        assert!(!app.is_launcher(), "Play Game starts it");
        assert_eq!(*started.borrow(), ["game-2"]);
    }

    #[test]
    fn keeping_the_game_removes_nothing() {
        let mut rig = rig(3, None, None);
        ask_remove(&mut rig.app, 0);
        tap_spot(&mut rig.app, LauncherSpot::CancelRemove);
        assert!(rig.removed.borrow().is_empty());
        assert_eq!(rig.count.get(), 3);
        // Back closes the question too.
        ask_remove(&mut rig.app, 0);
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
        assert!(!rig.app.exit_requested());
        // And once more for the action sheet under it, if it is still up.
        while rig.app.scene().unwrap().has_dialog() {
            rig.app.on_key(&back(), None, ElementState::Pressed, false);
            rig.app.on_key(&back(), None, ElementState::Released, false);
        }
        assert!(!rig.app.exit_requested());
        assert!(rig.removed.borrow().is_empty());
    }

    /// Counts how often the system bars are hidden again.
    fn count_system_ui(app: &mut MobileApp) -> Rc<Cell<u32>> {
        let hidden = Rc::new(Cell::new(0));
        let count = hidden.clone();
        app.set_system_ui(move || count.set(count.get() + 1));
        hidden
    }

    #[test]
    fn a_resize_to_the_same_size_between_the_two_halves_of_a_tap_keeps_the_tap() {
        let mut rig = rig(0, None, None);
        let (x, y) = spot(&mut rig.app, LauncherSpot::Add);
        rig.app.on_touch(1, TouchPhase::Started, x, y);
        // Hiding the system bars makes the system send the same size again.
        rig.app.on_resize(PhysicalSize::new(W, H));
        rig.app.on_touch(1, TouchPhase::Ended, x, y);
        assert!(rig.app.scene().unwrap().has_dialog(), "the Add menu opens");
    }

    #[test]
    fn a_resize_to_the_same_size_does_not_hide_the_system_bars_again() {
        let mut rig = rig(0, None, None);
        let hidden = count_system_ui(&mut rig.app);
        rig.app.on_resize(PhysicalSize::new(W, H));
        assert_eq!(hidden.get(), 0, "nothing changed");
        rig.app.on_resize(PhysicalSize::new(H, W));
        assert_eq!(hidden.get(), 1, "a rotation hides them once");
        // The system's echo of that rotation is ignored.
        rig.app.on_resize(PhysicalSize::new(H, W));
        assert_eq!(hidden.get(), 1);
        assert_eq!(rig.app.scene().unwrap().size(), (H, W));
    }

    #[test]
    fn a_real_resize_between_the_two_halves_of_a_tap_cancels_it() {
        let mut rig = rig(0, None, None);
        let (x, y) = spot(&mut rig.app, LauncherSpot::Add);
        rig.app.on_touch(1, TouchPhase::Started, x, y);
        rig.app.on_resize(PhysicalSize::new(H, W));
        rig.app.on_touch(1, TouchPhase::Ended, x, y);
        assert!(!rig.app.scene().unwrap().has_dialog());
    }

    #[test]
    fn a_resize_to_the_same_size_keeps_a_finger_held_on_the_game() {
        let mut app = app();
        count_system_ui(&mut app);
        app.on_touch(1, TouchPhase::Started, 1200.0, 540.0);
        let held = app.tracker().snapshot();
        app.on_resize(PhysicalSize::new(W, H));
        assert_eq!(app.tracker().snapshot(), held);
        assert!(app.game_fingers.contains(&1));
    }

    #[test]
    fn the_library_lists_what_is_there_when_it_is_refreshed() {
        let mut rig = rig(1, None, None);
        rig.count.set(4);
        rig.app.refresh_games();
        assert_eq!(rig.app.scene().unwrap().games().len(), 4);
    }

    // --- the settings screen and the SoundFont ------------------------------------------------

    /// The bytes of a SoundFont as far as the app checks: RIFF, a size and the form type.
    fn soundfont_bytes(payload: usize) -> Vec<u8> {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&u32::try_from(payload + 4).unwrap().to_le_bytes());
        bytes.extend_from_slice(b"sfbk");
        bytes.resize(12 + payload, 0);
        bytes
    }

    fn soundfont_picker(name: &str, bytes: Vec<u8>) -> Arc<FakePicker> {
        Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering(
                picked(PickedKind::File, name),
                vec![(name.to_owned(), bytes)],
            )
        })
    }

    /// The library app with the settings kept below `home`, as the entry point sets them up.
    fn settings_rig(picker: Option<Arc<FakePicker>>, home: &Dest, games: &Dest) -> Rig {
        let mut rig = rig(1, picker, Some(games));
        rig.app.set_settings(
            home.0.join("internal/settings.ini"),
            home.0.join("Soundfonts"),
        );
        rig
    }

    /// Taps the gear: the settings modal opens over the library.
    fn open_settings(app: &mut MobileApp) {
        tap_spot(app, LauncherSpot::Settings);
        assert!(app.session.is_open());
    }

    /// Opens the library options sheet (the SoundFont file, the shared folder).
    fn open_options(app: &mut MobileApp) {
        tap_spot(app, LauncherSpot::Options);
        assert!(app.scene().unwrap().has_dialog());
    }

    fn option_index(app: &MobileApp, label: &str) -> Option<usize> {
        app.scene()
            .unwrap()
            .options()
            .iter()
            .position(|option| option.label == label)
    }

    /// Taps option `label` of the options sheet, which is up.
    fn tap_option(app: &mut MobileApp, label: &str) {
        let at = option_index(app, label).unwrap_or_else(|| panic!("no option {label}"));
        tap_spot(app, LauncherSpot::Option(at));
    }

    fn row_value(app: &MobileApp) -> String {
        app.settings_rows().unwrap()[0].value.clone()
    }

    /// Chooses the SoundFont the picker answers with, and waits for the copy to end.
    fn choose_soundfont(rig: &mut Rig) {
        open_options(&mut rig.app);
        tap_option(&mut rig.app, "Choose a file");
        tick_until(&mut rig.app, |app| {
            app.soundfont_job.is_none() && app.scene().is_some_and(|s| s.message().is_some())
        });
    }

    /// The window pixel at the middle of `which` on the open settings modal.
    fn modal_spot(app: &mut MobileApp, which: wolf_host::ModalSpot) -> (f64, f64) {
        let (width, height) = app.screen;
        let (x, y) = app
            .session
            .modal_spot(width, height, which)
            .expect("the modal is open");
        (f64::from(x), f64::from(y))
    }

    fn tap_modal(app: &mut MobileApp, which: wolf_host::ModalSpot) {
        let at = modal_spot(app, which);
        tap_at(app, at);
    }

    /// Opens the settings of a running game with the system Back button.
    fn tap_gear_of(app: &mut MobileApp) {
        let back = Key::Named(NamedKey::BrowserBack);
        app.on_key(&back, None, ElementState::Pressed, false);
        app.on_key(&back, None, ElementState::Released, false);
    }

    fn game_zero_context() -> SettingsContext {
        SettingsContext::Game {
            title: "Game 0".to_owned(),
            game_id: "game-0".to_owned(),
        }
    }

    /// Opens "Game Settings" of the first game from its action sheet.
    fn open_game_settings(app: &mut MobileApp) {
        tap_spot(app, LauncherSpot::CardMenu(0));
        tap_spot(app, LauncherSpot::GameSettings);
        assert!(app.session.is_open());
    }

    #[test]
    fn the_library_gear_opens_the_system_settings_and_its_button_only_closes() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        open_settings(&mut rig.app);
        assert_eq!(rig.app.session.context(), &SettingsContext::System);
        tap_modal(&mut rig.app, wolf_host::ModalSpot::Return);
        assert!(!rig.app.session.is_open());
        assert!(rig.app.is_launcher());
        assert!(!rig.app.exit_requested());
    }

    #[test]
    fn game_settings_of_the_action_sheet_are_kept_for_that_game_alone() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        open_game_settings(&mut rig.app);
        assert_eq!(rig.app.session.context(), &game_zero_context());
        assert!(!rig.app.session.settings().left_handed);
        tap_modal(&mut rig.app, wolf_host::ModalSpot::LeftHanded);
        assert!(rig.app.session.settings().left_handed);
        tap_modal(&mut rig.app, wolf_host::ModalSpot::Close);
        assert!(!rig.app.session.is_open());
        // Only the difference is on disk, in the game's file; the system's file was never written.
        let file = games.0.join("GameSettings/game-0.ini");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("left_handed=1"), "{text}");
        assert!(!text.contains("pad_opacity"), "{text}");
        assert!(!home.0.join("internal/settings.ini").exists());
        // The library is back on the system settings, and the context with them.
        assert_eq!(rig.app.session.context(), &SettingsContext::System);
        assert!(!rig.app.session.settings().left_handed);
        assert!(rig.app.game_scope.is_none());
        // The gear shows the system's: the game's choice did not leak into them.
        open_settings(&mut rig.app);
        assert!(!rig.app.session.settings().left_handed);
    }

    #[test]
    fn game_settings_start_from_the_overrides_on_disk_over_the_system_settings() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let file = games.0.join("GameSettings/game-0.ini");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "left_handed=1\n").unwrap();
        open_game_settings(&mut rig.app);
        assert!(rig.app.session.settings().left_handed);
        // Everything the file leaves out is the system's.
        assert_eq!(
            rig.app.session.settings().pad_opacity,
            PlayerSettings::default().pad_opacity
        );
    }

    #[test]
    fn reset_to_defaults_drops_the_overrides_and_keeps_the_modal_open() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let file = games.0.join("GameSettings/game-0.ini");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "left_handed=1\n").unwrap();
        open_game_settings(&mut rig.app);
        assert!(rig.app.session.settings().left_handed);
        tap_modal(&mut rig.app, wolf_host::ModalSpot::Return);
        assert!(rig.app.session.is_open());
        assert!(!file.exists());
        assert!(!rig.app.session.settings().left_handed);
        assert!(!rig.app.session.has_unsaved());
        tap_modal(&mut rig.app, wolf_host::ModalSpot::Close);
        assert!(!file.exists(), "closing writes nothing back");
    }

    #[test]
    fn a_game_runs_with_its_overrides_and_the_library_goes_back_to_the_systems() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let file = games.0.join("GameSettings/game-0.ini");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "left_handed=1\n").unwrap();
        rig.app.start_game(0);
        assert!(!rig.app.is_launcher());
        assert!(rig.app.player_settings().left_handed);
        assert_eq!(rig.app.session.context(), &game_zero_context());
        // The gear of the game edits the game's file, and its button returns to the library.
        tap_gear_of(&mut rig.app);
        assert!(rig.app.session.is_open());
        tap_modal(&mut rig.app, wolf_host::ModalSpot::LeftHanded);
        assert!(!rig.app.session.settings().left_handed);
        tap_modal(&mut rig.app, wolf_host::ModalSpot::Return);
        assert!(rig.app.is_launcher());
        assert!(
            !file.exists(),
            "the override equals the system's settings again, so nothing is kept"
        );
        assert!(!home.0.join("internal/settings.ini").exists());
        assert_eq!(rig.app.session.context(), &SettingsContext::System);
        assert!(!rig.app.session.settings().left_handed);
    }

    #[test]
    fn every_touch_on_the_library_modal_draws_it_again() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        open_settings(&mut rig.app);
        let _ = std::mem::take(&mut rig.app.overlay_dirty);
        let (x, y) = modal_spot(&mut rig.app, wolf_host::ModalSpot::LeftHanded);
        for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
            rig.app.on_touch(1, phase, x, y);
            assert!(
                std::mem::take(&mut rig.app.overlay_dirty),
                "{phase:?} left the modal undrawn"
            );
        }
        // A switch snaps: the frame the tap asks for is the last one, nothing keeps moving.
        assert!(!rig.app.session.is_animating());
    }

    #[test]
    fn the_gear_opens_the_settings_modal_over_the_library_and_back_closes_it() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        open_settings(&mut rig.app);
        assert!(rig.app.is_launcher(), "the library stays under the modal");
        // The system key closes the modal; on the library it leaves the app.
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!rig.app.session.is_open());
        assert!(!rig.app.exit_requested());
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(rig.app.exit_requested());
    }

    #[test]
    fn the_open_modal_takes_the_touches_the_library_would_get() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let card = spot(&mut rig.app, LauncherSpot::Card(0));
        open_settings(&mut rig.app);
        rig.app.on_touch(1, TouchPhase::Started, card.0, card.1);
        rig.app.on_touch(1, TouchPhase::Ended, card.0, card.1);
        assert!(rig.app.is_launcher(), "no game started under the modal");
    }

    #[test]
    fn the_options_sheet_offers_the_soundfont_file_and_back_closes_it() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        open_options(&mut rig.app);
        let options = rig.app.scene().unwrap().options().to_vec();
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].label, "Choose a file");
        assert_eq!(options[0].detail, "Soundfont: Built-in (microGM)");
        assert_eq!(row_value(&rig.app), "Built-in (microGM)");
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!rig.app.scene().unwrap().has_dialog());
        assert!(!rig.app.exit_requested());
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(rig.app.exit_requested());
    }

    #[test]
    fn without_a_place_to_keep_settings_the_player_is_told() {
        let mut rig = rig(1, None, None);
        tap_spot(&mut rig.app, LauncherSpot::Settings);
        assert!(!rig.app.session.is_open());
        assert!(rig.app.scene().unwrap().message().is_some());
    }

    #[test]
    fn choosing_a_soundfont_asks_the_picker_copies_it_and_shows_it() {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = soundfont_picker("Piano.sf2", soundfont_bytes(5000));
        let mut rig = settings_rig(Some(picker.clone()), &home, &games);
        choose_soundfont(&mut rig);
        assert_eq!(*picker.shown.lock().unwrap(), ["soundfont"]);
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some("Soundfont set to Piano.sf2")
        );
        assert_eq!(row_value(&rig.app), "Piano.sf2 (5 KB)");
        assert_eq!(
            std::fs::read(home.0.join("Soundfonts/Piano.sf2")).unwrap(),
            soundfont_bytes(5000)
        );
        assert_eq!(
            wolf_host::Settings::load(&home.0.join("internal/settings.ini")).soundfont,
            wolf_host::SoundFontChoice::File("Piano.sf2".into())
        );
        // A SoundFont is not a game: nothing went to the library's folder.
        assert_eq!(games.entries(), Vec::<String>::new());
        assert!(rig.app.import.is_none());
        // The progress is gone, and the options now offer the built-in one.
        assert!(!rig.app.scene().unwrap().has_dialog());
        assert!(option_index(&rig.app, "Use the built-in one").is_some());
    }

    #[test]
    fn a_file_that_is_no_soundfont_says_so_and_changes_nothing() {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = soundfont_picker("Fake.sf2", b"definitely not a soundfont".to_vec());
        let mut rig = settings_rig(Some(picker), &home, &games);
        choose_soundfont(&mut rig);
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some("That file is not a SoundFont (.sf2).")
        );
        assert_eq!(row_value(&rig.app), "Built-in (microGM)");
        assert!(!home.0.join("internal/settings.ini").exists());
        let left = std::fs::read_dir(home.0.join("Soundfonts")).map_or(0, Iterator::count);
        assert_eq!(left, 0, "no copy, not even a hidden one");
    }

    #[test]
    fn a_pick_that_is_not_a_sf2_or_was_backed_out_of_says_so_or_nothing() {
        for (kind, name, expected) in [
            (PickedKind::Rejected, "Data.wolf", Some(".sf2")),
            (PickedKind::File, "Game.zip", Some(".sf2")),
            (PickedKind::Error, "", Some("could not be opened")),
            (PickedKind::Cancelled, "", None),
        ] {
            let (home, games) = (Dest::new(), Dest::new());
            let picker = Arc::new(FakePicker::answering(picked(kind, name), Vec::new()));
            let mut rig = settings_rig(Some(picker), &home, &games);
            open_options(&mut rig.app);
            tap_option(&mut rig.app, "Choose a file");
            tick(&mut rig.app);
            assert!(rig.app.soundfont_job.is_none(), "{kind:?}");
            let message = rig.app.scene().unwrap().message();
            match expected {
                Some(text) => assert!(
                    message.is_some_and(|m| m.contains(text)),
                    "{kind:?}: {message:?}"
                ),
                None => assert_eq!(message, None, "{kind:?}"),
            }
            assert_eq!(row_value(&rig.app), "Built-in (microGM)");
        }
    }

    #[test]
    fn a_game_pick_still_rejects_a_sf2_file() {
        // The game flow is untouched: the Java side answers `rejected` for it, and the importer
        // says what a game pick wants.
        let dest = Dest::new();
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Rejected, "Piano.sf2"),
            Vec::new(),
        ));
        let mut rig = rig(0, Some(picker.clone()), Some(&dest));
        tap_add(&mut rig.app);
        tap_spot(&mut rig.app, LauncherSpot::AddFile);
        tick(&mut rig.app);
        assert_eq!(*picker.shown.lock().unwrap(), ["file"]);
        let message = rig.app.scene().unwrap().message().unwrap();
        assert!(message.contains(".zip"), "{message}");
        assert!(rig.app.soundfont_job.is_none());
    }

    #[test]
    fn cancelling_in_the_middle_of_the_copy_leaves_the_old_choice_and_no_partial_file() {
        let (home, games) = (Dest::new(), Dest::new());
        std::fs::create_dir_all(home.0.join("Soundfonts")).unwrap();
        std::fs::write(home.0.join("Soundfonts/Old.sf2"), soundfont_bytes(10)).unwrap();
        std::fs::create_dir_all(home.0.join("internal")).unwrap();
        std::fs::write(
            home.0.join("internal/settings.ini"),
            "soundfont=file:Old.sf2\n",
        )
        .unwrap();
        let picker = soundfont_picker("New.sf2", soundfont_bytes(5000));
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut rig = settings_rig(Some(picker.clone()), &home, &games);
        open_options(&mut rig.app);
        tap_option(&mut rig.app, "Choose a file");
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.is_importing())
        });
        tap_spot(&mut rig.app, LauncherSpot::CancelImport);
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.soundfont_job.is_none());
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some("Adding the SoundFont was cancelled.")
        );
        assert_eq!(row_value(&rig.app), "Old.sf2 (22 B)");
        let mut names: Vec<String> = std::fs::read_dir(home.0.join("Soundfonts"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["Old.sf2"]);
        assert_eq!(
            std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap(),
            "soundfont=file:Old.sf2\n"
        );
    }

    #[test]
    fn back_in_the_middle_of_the_copy_asks_to_stop_it_and_stays_on_the_library() {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = soundfont_picker("New.sf2", soundfont_bytes(5000));
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut rig = settings_rig(Some(picker.clone()), &home, &games);
        open_options(&mut rig.app);
        tap_option(&mut rig.app, "Choose a file");
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| s.is_importing())
        });
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| app.soundfont_job.is_none());
        assert!(rig.app.is_launcher());
        assert!(!rig.app.exit_requested());
        assert_eq!(row_value(&rig.app), "Built-in (microGM)");
    }

    #[test]
    fn using_the_built_in_one_deletes_the_copy_and_is_offered_only_while_a_file_is_chosen() {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = soundfont_picker("Piano.sf2", soundfont_bytes(500));
        let mut rig = settings_rig(Some(picker), &home, &games);
        open_options(&mut rig.app);
        assert!(option_index(&rig.app, "Use the built-in one").is_none());
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        choose_soundfont(&mut rig);
        open_options(&mut rig.app);
        tap_option(&mut rig.app, "Use the built-in one");
        assert_eq!(row_value(&rig.app), "Built-in (microGM)");
        assert!(!home.0.join("Soundfonts/Piano.sf2").exists());
        let saved = std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap();
        assert!(saved.contains("soundfont=builtin\n"), "{saved}");
        assert_eq!(
            rig.app.scene().unwrap().message(),
            Some("Using the built-in SoundFont.")
        );
        open_options(&mut rig.app);
        assert!(option_index(&rig.app, "Use the built-in one").is_none());
    }

    #[test]
    fn a_chosen_file_that_vanished_shows_the_built_in_one_when_the_screen_opens() {
        let (home, games) = (Dest::new(), Dest::new());
        std::fs::create_dir_all(home.0.join("internal")).unwrap();
        std::fs::write(
            home.0.join("internal/settings.ini"),
            "soundfont=file:Gone.sf2\n",
        )
        .unwrap();
        let mut rig = settings_rig(None, &home, &games);
        assert_eq!(row_value(&rig.app), "Built-in (microGM)");
        open_options(&mut rig.app);
        assert!(option_index(&rig.app, "Use the built-in one").is_none());
    }

    #[test]
    fn the_choice_survives_a_new_app_instance() {
        let (home, games) = (Dest::new(), Dest::new());
        let picker = soundfont_picker("Piano.sf2", soundfont_bytes(5000));
        let mut first = settings_rig(Some(picker), &home, &games);
        choose_soundfont(&mut first);
        drop(first);
        let second = settings_rig(None, &home, &games);
        assert_eq!(row_value(&second.app), "Piano.sf2 (5 KB)");
    }

    #[test]
    fn a_rotation_with_the_options_sheet_open_is_not_swallowed() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let hidden = count_system_ui(&mut rig.app);
        open_options(&mut rig.app);
        // The system's echo of the same size changes nothing.
        rig.app.on_resize(PhysicalSize::new(W, H));
        assert_eq!(hidden.get(), 0);
        assert!(rig.app.scene().unwrap().has_dialog());
        // A real rotation lays the screen out again, with the sheet kept.
        rig.app.on_resize(PhysicalSize::new(H, W));
        assert_eq!(hidden.get(), 1);
        assert!(rig.app.scene().unwrap().has_dialog());
        assert_eq!(rig.app.scene().unwrap().size(), (H, W));
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(!rig.app.scene().unwrap().has_dialog());
    }

    #[test]
    fn a_resize_to_the_same_size_between_the_halves_of_a_tap_on_settings_keeps_the_tap() {
        let (home, games) = (Dest::new(), Dest::new());
        let mut rig = settings_rig(None, &home, &games);
        let (x, y) = spot(&mut rig.app, LauncherSpot::Settings);
        rig.app.on_touch(1, TouchPhase::Started, x, y);
        rig.app.on_resize(PhysicalSize::new(W, H));
        rig.app.on_touch(1, TouchPhase::Ended, x, y);
        assert!(rig.app.session.is_open());
        // A real rotation between the halves cancels it, as for Add game.
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
        assert!(!rig.app.session.is_open());
        let (x, y) = spot(&mut rig.app, LauncherSpot::Settings);
        rig.app.on_touch(1, TouchPhase::Started, x, y);
        rig.app.on_resize(PhysicalSize::new(H, W));
        rig.app.on_touch(1, TouchPhase::Ended, x, y);
        assert!(!rig.app.session.is_open());
    }

    #[test]
    fn every_button_is_on_the_screen_and_works_at_the_portrait_and_landscape_sizes() {
        let inside = |(x, y): (f64, f64), (w, h): (u32, u32)| {
            x > 0.0 && x < f64::from(w) && y > 0.0 && y < f64::from(h)
        };
        for size in PORTRAIT.iter().flat_map(|&(w, h)| [(w, h), (h, w)]) {
            let (home, games) = (Dest::new(), Dest::new());
            let picker = soundfont_picker("Piano.sf2", soundfont_bytes(500));
            picker
                .hold
                .store(true, std::sync::atomic::Ordering::Relaxed);
            let mut rig = settings_rig(Some(picker.clone()), &home, &games);
            rig.app.on_resize(PhysicalSize::new(size.0, size.1));
            // The library's header buttons and its first card.
            for which in [
                LauncherSpot::Settings,
                LauncherSpot::Add,
                LauncherSpot::Options,
                LauncherSpot::Card(0),
            ] {
                assert!(
                    inside(spot(&mut rig.app, which), size),
                    "{size:?}: {which:?}"
                );
            }
            // The options sheet, the copy's Cancel, then the modal by the gear.
            open_options(&mut rig.app);
            let choose = option_index(&rig.app, "Choose a file").unwrap();
            assert!(
                inside(spot(&mut rig.app, LauncherSpot::Option(choose)), size),
                "{size:?}: Choose a file"
            );
            tap_option(&mut rig.app, "Choose a file");
            tick_until(&mut rig.app, |app| {
                app.scene().is_some_and(|s| s.is_importing())
            });
            assert!(
                inside(spot(&mut rig.app, LauncherSpot::CancelImport), size),
                "{size:?}: copy Cancel"
            );
            tap_spot(&mut rig.app, LauncherSpot::CancelImport);
            picker
                .hold
                .store(false, std::sync::atomic::Ordering::Relaxed);
            tick_until(&mut rig.app, |app| app.soundfont_job.is_none());
            open_settings(&mut rig.app);
            rig.app.on_key(&back(), None, ElementState::Pressed, false);
            assert!(!rig.app.session.is_open(), "{size:?}");
        }
    }

    // ----- customization: favorites and the details of a game -----

    mod customization {
        use super::*;
        use pretty_assertions::assert_eq;

        /// An app on a real library in a temp folder: one game, the settings in `internal`.
        struct Custom {
            app: MobileApp,
            root: Dest,
        }

        impl Custom {
            fn new(picker: Option<Arc<FakePicker>>) -> Self {
                let root = Dest::new();
                for (path, bytes) in [
                    ("Games/Fixture Game/Data/BasicData/Game.dat", game_dat()),
                    ("Games/Fixture Game/Game.exe", b"MZ".to_vec()),
                ] {
                    let file = root.0.join(path);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(file, bytes).unwrap();
                }
                let app = Self::app_over(&root, picker);
                Self { app, root }
            }

            /// A new run of the app over the files in `root`.
            fn app_over(root: &Dest, picker: Option<Arc<FakePicker>>) -> MobileApp {
                let library = crate::library::DiskLibrary {
                    location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
                    key_file: None,
                    legacy: None,
                    saves_root: Some(root.0.join("internal")),
                    with_audio: false,
                    registry: std::rc::Rc::default(),
                    soundfonts: crate::midi::SoundFontPlan::default(),
                    patches: None,
                };
                let mut app = MobileApp::launcher(Box::new(library));
                app.set_settings(
                    root.0.join("internal/settings.ini"),
                    root.0.join("Soundfonts"),
                );
                if let Some(picker) = picker {
                    app.set_picker(picker);
                }
                app.on_resize(PhysicalSize::new(W, H));
                app
            }

            fn game(&self) -> wolf_host::sideload::GameDescriptor {
                self.app.scene().unwrap().games()[0].clone()
            }

            fn settings_text(&self) -> String {
                std::fs::read_to_string(self.root.0.join("internal/settings.ini"))
                    .unwrap_or_default()
            }
        }

        /// A real 8 x 8 PNG.
        fn png() -> Vec<u8> {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            bytes.into_inner()
        }

        #[test]
        fn the_favorite_row_stars_the_game_and_the_star_stays_through_a_rescan_and_a_new_run() {
            let mut custom = Custom::new(None);
            assert!(!custom.game().is_favorite);
            tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
            tap_spot(&mut custom.app, LauncherSpot::FavoriteRow);
            assert!(custom.game().is_favorite);
            assert!(
                custom.settings_text().contains("favorite=fixture-game"),
                "{}",
                custom.settings_text()
            );
            custom.app.refresh_games();
            assert!(custom.game().is_favorite, "a rescan keeps the star");
            let again = Custom::app_over(&custom.root, None);
            assert!(again.scene().unwrap().games()[0].is_favorite, "a new run");

            // The same row takes it away.
            tap_spot(&mut custom.app, LauncherSpot::FavoriteRow);
            assert!(!custom.game().is_favorite);
            assert!(!custom.settings_text().contains("favorite="));
        }

        #[test]
        fn the_details_sheet_saves_a_title_and_a_version_the_library_then_shows() {
            let mut custom = Custom::new(None);
            tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
            tap_spot(&mut custom.app, LauncherSpot::EditRow);
            tap_spot(&mut custom.app, LauncherSpot::TitleField);
            custom.app.on_ime_commit(" Remix".to_owned());
            tap_spot(&mut custom.app, LauncherSpot::SaveDetails);
            assert_eq!(custom.game().title, "New Game Remix");
            // And it is still there at the next run.
            let again = Custom::app_over(&custom.root, None);
            assert_eq!(again.scene().unwrap().games()[0].title, "New Game Remix");
        }

        #[test]
        fn change_icon_opens_the_image_picker_and_the_picked_image_becomes_the_icon() {
            let picker = Arc::new(FakePicker::answering(
                picked(PickedKind::File, "cover.png"),
                vec![("cover.png".to_owned(), png())],
            ));
            let mut custom = Custom::new(Some(picker.clone()));
            tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
            tap_spot(&mut custom.app, LauncherSpot::EditRow);
            tap_spot(&mut custom.app, LauncherSpot::ChangeIcon);
            assert_eq!(*picker.shown.lock().unwrap(), ["image"]);
            tick_until(&mut custom.app, |app| {
                app.scene().unwrap().details_form().icon
                    != wolf_host::slint_launcher::IconEdit::Keep
            });
            tap_spot(&mut custom.app, LauncherSpot::SaveDetails);
            assert_eq!(custom.game().icon, Some(png()));
        }

        #[test]
        fn a_file_that_is_no_image_is_said_and_changes_nothing() {
            for (kind, bytes) in [
                (PickedKind::Rejected, png()),
                (PickedKind::File, b"not an image".to_vec()),
            ] {
                let picker = Arc::new(FakePicker::answering(
                    picked(kind, "cover.png"),
                    vec![("cover.png".to_owned(), bytes)],
                ));
                let mut custom = Custom::new(Some(picker));
                tap_spot(&mut custom.app, LauncherSpot::CardMenu(0));
                tap_spot(&mut custom.app, LauncherSpot::EditRow);
                tap_spot(&mut custom.app, LauncherSpot::ChangeIcon);
                tick_until(&mut custom.app, |app| app.awaiting_pick.is_none());
                let scene = custom.app.scene().unwrap();
                assert!(scene.message().is_some(), "{kind:?}: the player is told");
                assert_eq!(
                    scene.details_form().icon,
                    wolf_host::slint_launcher::IconEdit::Keep
                );
            }
        }
    }

    // ----- progress notifications and the wake lock of the jobs -----

    mod job_notifications {
        use super::*;
        use crate::picker::fake::PostedNotification;
        use pretty_assertions::assert_eq;
        use std::sync::atomic::Ordering;
        use wolf_host::import::Progress;

        fn progress(files: (usize, usize), bytes: (u64, u64)) -> Progress {
            Progress {
                files_done: files.0,
                files_total: files.1,
                bytes_done: bytes.0,
                bytes_total: bytes.1,
            }
        }

        fn posted(picker: &FakePicker) -> Vec<PostedNotification> {
            picker.notifications.lock().unwrap().clone()
        }

        #[test]
        fn the_import_status_shows_percent_megabytes_and_files_or_just_the_files_found() {
            const MB: u64 = 1024 * 1024;
            assert_eq!(
                import_status(&progress((3, 12), (5 * MB / 2, 10 * MB))),
                "25% \u{2022} 2.5 MB / 10.0 MB (3/12 files)"
            );
            assert_eq!(
                import_status(&progress((7, 0), (0, 0))),
                "Extracting files (7 files)..."
            );
            assert_eq!(percent_of(&progress((0, 0), (0, 0)), true), 0);
            // Never above 100, whatever the counts say.
            assert_eq!(percent_of(&progress((0, 0), (11, 10)), true), 100);
            assert_eq!(
                percent_of(&progress((0, 0), (u64::MAX, u64::MAX)), true),
                100
            );
        }

        #[test]
        fn the_removal_status_counts_files() {
            assert_eq!(
                removal_status(&progress((50, 200), (0, 0))),
                "25% \u{2022} Deleting files (50/200)"
            );
            assert_eq!(
                removal_status(&progress((0, 0), (0, 0))),
                "0% \u{2022} Deleting files (0/0)"
            );
        }

        #[test]
        fn a_notification_waits_for_a_change_and_for_a_quarter_of_a_second() {
            let mut throttle = NoticeThrottle::default();
            let start = Instant::now();
            assert!(throttle.allows(start, "0%"), "the first goes out at once");
            assert!(
                !throttle.allows(start + Duration::from_millis(10), "1%"),
                "too soon"
            );
            assert!(
                !throttle.allows(start + Duration::from_millis(400), "0%"),
                "nothing changed"
            );
            assert!(throttle.allows(start + Duration::from_millis(250), "1%"));
            assert!(!throttle.allows(start + Duration::from_millis(300), "2%"));
            throttle.reset();
            assert!(throttle.allows(start + Duration::from_millis(301), "2%"));
        }

        #[test]
        fn an_import_posts_its_progress_and_a_dismissible_end_and_holds_the_wake_lock_meanwhile() {
            let dest = Dest::new();
            let picker = Arc::new(FakePicker::answering(
                picked(PickedKind::Folder, "Fixture Game"),
                files(),
            ));
            picker.hold.store(true, Ordering::Relaxed);
            let mut rig = rig(0, Some(picker.clone()), Some(&dest));
            tap_add(&mut rig.app);
            tap_spot(&mut rig.app, LauncherSpot::AddFolder);
            tick_until(&mut rig.app, |app| app.import.is_some());
            // The start is posted at once, ongoing, and the permission was asked for.
            let first = posted(&picker);
            assert_eq!(first[0].id, NOTIFICATION_IMPORT);
            assert_eq!(first[0].title, "Importing Fixture Game...");
            assert!(first[0].ongoing);
            assert_eq!(
                picker.notification_permission_asks.load(Ordering::Relaxed),
                1
            );
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire"]);

            picker.hold.store(false, Ordering::Relaxed);
            tick_until(&mut rig.app, |app| app.import.is_none());
            let all = posted(&picker);
            let last = all.last().unwrap();
            assert_eq!(last.id, NOTIFICATION_IMPORT);
            assert_eq!(last.title, "Import complete");
            assert!(last.status.starts_with("Added "), "{}", last.status);
            assert!(!last.ongoing, "the player can dismiss it");
            assert!(all[..all.len() - 1].iter().all(|n| n.ongoing));
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
        }

        #[test]
        fn a_cancelled_import_says_so_and_lets_the_lock_go() {
            let dest = Dest::new();
            let picker = Arc::new(FakePicker::answering(
                picked(PickedKind::Folder, "Fixture Game"),
                files(),
            ));
            picker.hold.store(true, Ordering::Relaxed);
            let mut rig = rig(0, Some(picker.clone()), Some(&dest));
            tap_add(&mut rig.app);
            tap_spot(&mut rig.app, LauncherSpot::AddFolder);
            tick_until(&mut rig.app, |app| {
                app.scene().is_some_and(|s| s.is_importing())
            });
            tap_spot(&mut rig.app, LauncherSpot::CancelImport);
            picker.hold.store(false, Ordering::Relaxed);
            tick_until(&mut rig.app, |app| app.import.is_none());
            let all = posted(&picker);
            let last = all.last().unwrap();
            assert_eq!(last.title, "Import cancelled");
            assert_eq!(last.status, "Fixture Game import cancelled");
            assert!(!last.ongoing);
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
        }

        #[test]
        fn a_failed_import_posts_the_reason() {
            let dest = Dest::new();
            let picker = Arc::new(FakePicker::answering(
                picked(PickedKind::Folder, "Fixture Game"),
                files(),
            ));
            // No room for the game.
            let picker = Arc::new(FakePicker {
                free: Some(1),
                ..Arc::try_unwrap(picker).ok().unwrap()
            });
            let mut rig = rig(0, Some(picker.clone()), Some(&dest));
            tap_add(&mut rig.app);
            tap_spot(&mut rig.app, LauncherSpot::AddFolder);
            tick_until(&mut rig.app, |app| {
                app.import.is_none() && app.scene().is_some_and(|s| s.message().is_some())
            });
            let all = posted(&picker);
            let last = all.last().unwrap();
            assert_eq!(last.title, "Import failed");
            assert!(!last.status.is_empty());
            assert!(!last.ongoing);
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
        }

        #[test]
        fn the_loop_follows_a_job_in_the_background_and_sleeps_when_there_is_none() {
            let dest = Dest::new();
            let picker = Arc::new(FakePicker::answering(
                picked(PickedKind::Folder, "Fixture Game"),
                files(),
            ));
            picker.hold.store(true, Ordering::Relaxed);
            let mut rig = rig(0, Some(picker.clone()), Some(&dest));
            // No job: the loop just waits for the window.
            assert!(matches!(rig.app.background_flow(), ControlFlow::Wait));
            tap_add(&mut rig.app);
            tap_spot(&mut rig.app, LauncherSpot::AddFolder);
            tick_until(&mut rig.app, |app| app.import.is_some());
            // The app has no window now: only the background poll runs the job to its end.
            assert!(rig.app.presenter.is_none());
            let before = Instant::now();
            match rig.app.background_flow() {
                ControlFlow::WaitUntil(at) => {
                    let wait = at.saturating_duration_since(before);
                    assert!(wait <= Duration::from_millis(260), "{wait:?}");
                    assert!(wait >= Duration::from_millis(200), "{wait:?}");
                }
                other => panic!("expected a wake-up in a quarter second, got {other:?}"),
            }
            picker.hold.store(false, Ordering::Relaxed);
            let until = Instant::now() + Duration::from_secs(20);
            while rig.app.import.is_some() {
                assert!(Instant::now() < until, "gave up waiting");
                let _ = rig.app.background_flow();
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(matches!(rig.app.background_flow(), ControlFlow::Wait));
            assert_eq!(posted(&picker).last().unwrap().title, "Import complete");
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
        }

        #[test]
        fn a_removal_posts_its_progress_and_end_and_holds_the_wake_lock() {
            let mut rig = PatchRig::new();
            let picker = Arc::new(FakePicker::default());
            rig.app.set_picker(picker.clone());
            rig.app.show_library();
            ask_remove(&mut rig.app, 0);
            tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
            assert!(rig.app.remove_job.is_some());
            let first = posted(&picker);
            assert_eq!(first[0].id, NOTIFICATION_REMOVE);
            assert!(
                first[0].title.starts_with("Removing "),
                "{}",
                first[0].title
            );
            assert!(first[0].ongoing);
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire"]);
            tick_until(&mut rig.app, |app| app.remove_job.is_none());
            let all = posted(&picker);
            let last = all.last().unwrap();
            assert_eq!(last.id, NOTIFICATION_REMOVE);
            assert_eq!(last.title, "Removal complete");
            assert_eq!(last.status, "Removed New Game. Saves preserved.");
            assert!(!last.ongoing);
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
        }

        #[test]
        fn an_import_and_a_removal_together_keep_the_lock_until_the_last_ends() {
            let dest = Dest::new();
            let picker = Arc::new(FakePicker::default());
            let mut rig = rig(0, Some(picker.clone()), Some(&dest));
            let spare = Dest::new();
            let job = RemoveJob::start("A".to_owned(), spare.0.join("gone"), None, "a".to_owned());
            rig.app.remove_job = Some(job);
            rig.app.sync_wake_lock();
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire"]);
            rig.app.sync_wake_lock();
            assert_eq!(
                *picker.wake_locks.lock().unwrap(),
                ["acquire"],
                "asked for once"
            );
            tick_until(&mut rig.app, |app| app.remove_job.is_none());
            assert_eq!(*picker.wake_locks.lock().unwrap(), ["acquire", "release"]);
        }
    }

    // ----- the About section: the repository link and the check for a newer release -----

    mod about {
        use super::*;
        use pretty_assertions::assert_eq;
        use std::sync::atomic::Ordering;
        use wolf_host::update_check::{Release, UpdateStatus};

        const NEWER: &str = r#"{"tag_name":"v99.0.0","html_url":"https://evil.example"}"#;

        /// A launcher app whose picker reaches the web and answers a request for the latest
        /// release with `release`.
        fn web_app(release: Option<&str>) -> (MobileApp, Arc<FakePicker>, Dest) {
            let home = Dest::new();
            let picker = Arc::new(FakePicker::default());
            picker.web.store(true, Ordering::Relaxed);
            *picker.release.lock().unwrap() = release.map(str::to_owned);
            let (mut rig, ..) = (rig(1, Some(picker.clone()), None), ());
            rig.app.set_settings(
                home.0.join("internal/settings.ini"),
                home.0.join("Soundfonts"),
            );
            (rig.app, picker, home)
        }

        fn status(app: &MobileApp) -> UpdateStatus {
            app.session.update_status().clone()
        }

        fn checked(app: &mut MobileApp) -> UpdateStatus {
            app.check_for_updates();
            tick_until(app, |app| status(app) != UpdateStatus::Checking);
            status(app)
        }

        #[test]
        fn a_newer_release_is_reported_with_its_tag_and_an_older_or_missing_one_is_not() {
            let (mut app, picker, _home) = web_app(Some(NEWER));
            assert_eq!(status(&app), UpdateStatus::Unknown);
            assert_eq!(
                checked(&mut app),
                UpdateStatus::Available(Release {
                    tag: "v99.0.0".to_owned()
                })
            );
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);

            let (mut app, ..) = web_app(Some(r#"{"tag_name":"v0.0.1"}"#));
            assert_eq!(checked(&mut app), UpdateStatus::UpToDate);
            let (mut app, ..) = web_app(Some("<html>rate limited</html>"));
            assert_eq!(checked(&mut app), UpdateStatus::Failed);
            let (mut app, ..) = web_app(None);
            assert_eq!(checked(&mut app), UpdateStatus::Failed);
        }

        #[test]
        fn a_picker_that_cannot_reach_the_web_is_never_asked() {
            let (mut app, picker, _home) = web_app(Some(NEWER));
            picker.web.store(false, Ordering::Relaxed);
            app.check_for_updates();
            for _ in 0..20 {
                tick(&mut app);
            }
            assert_eq!(status(&app), UpdateStatus::Unknown);
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
        }

        #[test]
        fn a_build_that_only_opens_links_never_asks_github() {
            let (mut app, picker, _home) = web_app(Some(NEWER));
            picker.links_only.store(true, Ordering::Relaxed);
            app.check_for_updates();
            for _ in 0..20 {
                tick(&mut app);
            }
            assert_eq!(status(&app), UpdateStatus::Unknown);
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
            open_system(&mut app);
            tap_modal(&mut app, wolf_host::ModalSpot::Repository);
            assert_eq!(picker.urls.lock().unwrap().len(), 1);
        }

        #[test]
        fn a_check_under_way_is_not_started_twice() {
            let (mut app, picker, _home) = web_app(Some(NEWER));
            app.check_for_updates();
            app.check_for_updates();
            tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);
        }

        #[test]
        fn the_automatic_check_runs_at_most_once_a_day_and_remembers_when() {
            const T: u64 = 1_700_000_000;
            let (mut app, picker, home) = web_app(Some(NEWER));
            let fetches = || picker.fetches.load(Ordering::Relaxed);
            app.auto_check_for_updates_at(T);
            tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
            assert_eq!(fetches(), 1);
            assert!(matches!(status(&app), UpdateStatus::Available(_)));
            // Written to the file, where the next start finds it.
            let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
            assert_eq!(kept.last_update_check_epoch, T);
            assert!(kept.auto_check_updates);

            for later in [T, T + 60, T + 86_399] {
                app.auto_check_for_updates_at(later);
                assert_eq!(fetches(), 1, "too soon at {later}");
            }
            app.auto_check_for_updates_at(T + 86_400);
            tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
            assert_eq!(fetches(), 2);

            // A new start (a new app on the same file) is held to the same day.
            let mut again = rig(1, Some(picker.clone()), None).app;
            again.set_settings(
                home.0.join("internal/settings.ini"),
                home.0.join("Soundfonts"),
            );
            again.auto_check_for_updates_at(T + 86_400 + 5);
            assert_eq!(fetches(), 2);
            again.auto_check_for_updates_at(T + 2 * 86_400);
            tick_until(&mut again, |app| status(app) != UpdateStatus::Checking);
            assert_eq!(fetches(), 3);
        }

        #[test]
        fn the_automatic_check_is_off_when_the_player_turned_it_off_and_the_button_still_works() {
            let (mut app, picker, home) = web_app(Some(NEWER));
            std::fs::create_dir_all(home.0.join("internal")).unwrap();
            std::fs::write(
                home.0.join("internal/settings.ini"),
                "auto_check_updates=0\n",
            )
            .unwrap();
            app.set_settings(
                home.0.join("internal/settings.ini"),
                home.0.join("Soundfonts"),
            );
            app.auto_check_for_updates_at(1_700_000_000);
            for _ in 0..20 {
                tick(&mut app);
            }
            assert_eq!(status(&app), UpdateStatus::Unknown);
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
            // The file was not touched: no check happened.
            let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
            assert_eq!(kept.last_update_check_epoch, 0);
            // The manual button ignores both the switch and the day.
            assert!(matches!(checked(&mut app), UpdateStatus::Available(_)));
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 1);
        }

        #[test]
        fn the_automatic_check_needs_a_picker_that_reaches_the_web() {
            let (mut app, picker, home) = web_app(Some(NEWER));
            picker.links_only.store(true, Ordering::Relaxed);
            app.auto_check_for_updates_at(1_700_000_000);
            assert_eq!(picker.fetches.load(Ordering::Relaxed), 0);
            let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
            assert_eq!(
                kept.last_update_check_epoch, 0,
                "no check, nothing to remember"
            );
        }

        #[test]
        fn saving_the_settings_keeps_the_time_of_the_last_check() {
            const T: u64 = 1_700_000_000;
            let (mut app, _picker, home) = web_app(Some(NEWER));
            app.auto_check_for_updates_at(T);
            tick_until(&mut app, |app| status(app) != UpdateStatus::Checking);
            // The modal's copy of the settings is older than the check; an edit saves it all.
            let mut edited = app.session.settings().clone();
            edited.last_update_check_epoch = 0;
            edited.auto_check_updates = false;
            app.session.replace_settings(edited);
            app.save_settings(false);
            let kept = wolf_host::settings::Settings::load(&home.0.join("internal/settings.ini"));
            assert!(!kept.auto_check_updates, "the switch is the modal's");
            assert_eq!(kept.last_update_check_epoch, T, "the time is the app's");
        }

        /// Opens the settings on the System tab in a window tall enough to show its About section.
        fn open_system(app: &mut MobileApp) {
            app.on_resize(PhysicalSize::new(1280, 4800));
            tap_spot(app, LauncherSpot::Settings);
            assert!(app.session.is_open());
            app.session.open_tab(wolf_host::SettingsTab::System);
            // A drawer in a tall window shows the whole tab; the centered dialog scrolls it.
            app.session
                .set_presentation(wolf_host::SettingsPresentation::SideDrawer);
            app.settings_touched(true);
        }

        #[test]
        fn the_buttons_of_the_section_check_for_updates_and_open_the_repository() {
            let (mut app, picker, _home) = web_app(Some(NEWER));
            open_system(&mut app);
            tap_modal(&mut app, wolf_host::ModalSpot::Repository);
            assert_eq!(
                *picker.urls.lock().unwrap(),
                ["https://github.com/mysterken/EasyWolf"]
            );
            tap_modal(&mut app, wolf_host::ModalSpot::CheckUpdates);
            tick_until(&mut app, |app| {
                matches!(status(app), UpdateStatus::Available(_))
            });
            tap_modal(&mut app, wolf_host::ModalSpot::ViewRelease);
            assert_eq!(
                picker.urls.lock().unwrap().last().map(String::as_str),
                Some("https://github.com/mysterken/EasyWolf/releases/tag/v99.0.0"),
                "the link is made from the tag, not taken from the answer"
            );
        }

        #[test]
        fn a_link_off_the_repository_is_never_opened() {
            assert!(is_project_link("https://github.com/mysterken/EasyWolf"));
            assert!(is_project_link(
                "https://github.com/mysterken/EasyWolf/releases/tag/v1.2.3"
            ));
            for bad in [
                "https://github.com/mysterken/EasyWolf-evil",
                "https://github.com/mysterken/EasyWolfX/releases",
                "http://github.com/mysterken/EasyWolf",
                "https://evil.example/https://github.com/mysterken/EasyWolf",
                "intent://github.com/mysterken/EasyWolf",
                "",
            ] {
                assert!(!is_project_link(bad), "{bad}");
            }
        }
    }

    // ----- patches -----

    /// An app on a real library in a temp folder: one game with a map, patches kept in `Patches`.
    struct PatchRig {
        app: MobileApp,
        root: Dest,
    }

    impl PatchRig {
        fn new() -> Self {
            let root = Dest::new();
            for (path, bytes) in [
                ("Games/Fixture Game/Data/BasicData/Game.dat", game_dat()),
                (
                    "Games/Fixture Game/Data/MapData/a.mps",
                    b"base map".to_vec(),
                ),
            ] {
                let file = root.0.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
            let library = crate::library::DiskLibrary {
                location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
                key_file: None,
                legacy: None,
                saves_root: Some(root.0.join("internal")),
                with_audio: false,
                registry: std::rc::Rc::default(),
                soundfonts: crate::midi::SoundFontPlan::default(),
                patches: Some(PatchStore::new(root.0.join("Patches"))),
            };
            let mut app = MobileApp::launcher(Box::new(library));
            app.on_resize(PhysicalSize::new(W, H));
            Self { app, root }
        }

        fn store(&self) -> PatchStore {
            PatchStore::new(self.root.0.join("Patches"))
        }

        fn scene(&self) -> &LauncherScene {
            self.app.scene().unwrap()
        }

        /// Opens the first game's action sheet and taps Patch Manager. The patches open inside the
        /// sheet and a second tap on the header would fold them up again, so a sheet that already
        /// shows them is left as it is.
        fn open_patches(&mut self) {
            if self.scene().patches_game().is_some() {
                return;
            }
            if !self.scene().has_dialog() {
                tap_spot(&mut self.app, LauncherSpot::CardMenu(0));
            }
            tap_spot(&mut self.app, LauncherSpot::PatchesRow);
        }

        /// Adds a patch of `files` by way of the picker, a folder named `name`.
        fn add_patch(&mut self, name: &str, files: &[(&str, &[u8])]) {
            let files: Vec<(String, Vec<u8>)> = files
                .iter()
                .map(|(path, bytes)| (format!("{name}/{path}"), bytes.to_vec()))
                .collect();
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering(picked(PickedKind::Folder, name), files)
            });
            self.app.set_picker(picker);
            tap_spot(&mut self.app, LauncherSpot::AddPatch);
            let before = self.scene().message().map(str::to_owned);
            tap_spot(&mut self.app, LauncherSpot::AddPatchFolder);
            tick_until(&mut self.app, |app| {
                app.scene().is_some_and(|s| {
                    !s.is_importing() && s.message().is_some() && s.message() != before.as_deref()
                })
            });
        }

        fn rows(&self) -> Vec<(String, bool)> {
            self.scene()
                .patch_rows()
                .iter()
                .map(|row| (row.name.clone(), row.enabled))
                .collect()
        }

        /// What the game reads for `MapData/a.mps` when it is started now, then back to the
        /// library.
        fn started_map(&mut self) -> Option<Vec<u8>> {
            self.app.show_library();
            self.app.start_game(0);
            assert!(!self.app.is_launcher(), "the game did not start");
            let bytes = self.app.host.files.as_ref().unwrap().read("MapData/a.mps");
            self.app.show_library();
            bytes
        }
    }

    #[test]
    fn a_library_without_patches_and_a_packaged_game_show_nothing_about_them() {
        let (app, ..) = launcher(2);
        assert!(!app.scene().unwrap().patches_available());
        // A packaged game has no library screen at all.
        let packaged = MobileApp::new(idle_host(), 60);
        assert!(packaged.scene().is_none());
        assert!(!packaged.is_launcher());
    }

    #[test]
    fn the_cards_of_a_library_that_keeps_patches_have_the_button_and_the_screen_opens() {
        let mut rig = PatchRig::new();
        assert!(rig.scene().patches_available());
        rig.open_patches();
        assert_eq!(rig.scene().patches_game(), Some(0));
        assert!(rig.scene().patch_rows().is_empty());
        assert!(rig.app.scene().unwrap().is_patches_open());
        // Back returns to the library, and another Back leaves the app.
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
        assert!(!rig.app.scene().unwrap().is_patches_open());
    }

    #[test]
    fn a_picked_patch_is_added_listed_and_serves_its_bytes_to_the_next_start() {
        let mut rig = PatchRig::new();
        assert_eq!(rig.started_map(), Some(b"base map".to_vec()));
        rig.open_patches();
        rig.add_patch(
            "English",
            &[
                ("Data/mapdata/A.MPS", b"patched map"),
                ("Game.exe", b"MZ"),
                ("readme.txt", b"hi"),
            ],
        );
        let message = rig.scene().message().unwrap();
        assert!(
            message.starts_with("Added patch English (1 file)."),
            "{message}"
        );
        assert!(
            message.contains("2 files outside the Data folder"),
            "{message}"
        );
        assert_eq!(rig.rows(), [("English".to_owned(), true)]);
        assert!(
            rig.root
                .0
                .join("Patches/fixture-game/english/mapdata/A.MPS")
                .is_file()
        );
        assert_eq!(
            std::fs::read_dir(rig.root.0.join("Patches/fixture-game"))
                .unwrap()
                .count(),
            2,
            "the patch and its list, no staging folder"
        );
        // The player went back and the card is marked; the game starts patched.
        assert_eq!(rig.started_map(), Some(b"patched map".to_vec()));
        rig.open_patches();
        assert_eq!(rig.rows(), [("English".to_owned(), true)]);
        // Reading the game's own file never changed it.
        assert_eq!(
            std::fs::read(rig.root.0.join("Games/Fixture Game/Data/MapData/a.mps")).unwrap(),
            b"base map"
        );
    }

    #[test]
    fn turning_a_patch_off_moving_it_and_removing_it_change_what_the_game_starts_with() {
        let mut rig = PatchRig::new();
        rig.open_patches();
        rig.add_patch("Older", &[("MapData/a.mps", b"older")]);
        rig.add_patch("Newer", &[("MapData/a.mps", b"newer")]);
        assert_eq!(
            rig.rows(),
            [("Newer".to_owned(), true), ("Older".to_owned(), true)]
        );
        assert_eq!(rig.started_map(), Some(b"newer".to_vec()));
        rig.open_patches();

        // Move Newer down: Older wins.
        tap_spot(&mut rig.app, LauncherSpot::PatchDown(0));
        assert_eq!(
            rig.rows(),
            [("Older".to_owned(), true), ("Newer".to_owned(), true)]
        );
        assert_eq!(rig.started_map(), Some(b"older".to_vec()));
        rig.open_patches();

        // Turn Older off: Newer shows.
        tap_spot(&mut rig.app, LauncherSpot::PatchSwitch(0));
        assert_eq!(rig.rows()[0], ("Older".to_owned(), false));
        assert_eq!(rig.started_map(), Some(b"newer".to_vec()));
        rig.open_patches();

        // Remove Newer after the question: the base shows.
        tap_spot(&mut rig.app, LauncherSpot::PatchRemove(1));
        assert_eq!(rig.rows().len(), 2, "not before it is confirmed");
        tap_spot(&mut rig.app, LauncherSpot::ConfirmRemovePatch);
        assert_eq!(rig.rows(), [("Older".to_owned(), false)]);
        assert!(!rig.root.0.join("Patches/fixture-game/newer").exists());
        assert!(
            rig.scene()
                .message()
                .is_some_and(|m| m == "Removed patch Newer.")
        );
        assert_eq!(rig.started_map(), Some(b"base map".to_vec()));
    }

    #[test]
    fn reset_to_original_turns_every_patch_off_and_keeps_them() {
        let mut rig = PatchRig::new();
        rig.open_patches();
        rig.add_patch("One", &[("MapData/a.mps", b"one")]);
        rig.add_patch("Two", &[("MapData/a.mps", b"two")]);
        assert_eq!(rig.started_map(), Some(b"two".to_vec()));
        rig.open_patches();
        tap_spot(&mut rig.app, LauncherSpot::ResetPatches);
        assert_eq!(
            rig.rows(),
            [("Two".to_owned(), false), ("One".to_owned(), false)]
        );
        assert!(rig.scene().message().unwrap().contains("original files"));
        assert_eq!(rig.started_map(), Some(b"base map".to_vec()));
        assert_eq!(rig.store().list("fixture-game").len(), 2, "kept");
        // And back on again, by hand.
        rig.open_patches();
        tap_spot(&mut rig.app, LauncherSpot::PatchSwitch(1));
        assert_eq!(rig.started_map(), Some(b"one".to_vec()));
    }

    #[test]
    fn a_pick_that_is_no_patch_says_so_and_a_cancel_says_nothing_and_both_leave_nothing() {
        let mut rig = PatchRig::new();
        rig.open_patches();
        rig.add_patch("Notes", &[("readme.txt", b"hi"), ("Game.exe", b"MZ")]);
        let message = rig.scene().message().unwrap();
        assert!(message.contains("does not look like a patch"), "{message}");
        assert!(!rig.root.0.join("Patches").exists(), "nothing was written");
        assert!(rig.rows().is_empty());

        // A Data.wolf cannot be a patch.
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::File, "Data.wolf"),
            Vec::new(),
        ));
        rig.app.set_picker(picker.clone());
        tap_spot(&mut rig.app, LauncherSpot::AddPatch);
        tap_spot(&mut rig.app, LauncherSpot::AddPatchFile);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| {
                s.message()
                    .is_some_and(|m| m.contains(".wolf file cannot be a patch"))
            })
        });
        assert!(!rig.root.0.join("Patches").exists());

        // Backing out of the picker is no message at all.
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Cancelled, ""),
            Vec::new(),
        ));
        rig.app.set_picker(picker);
        rig.app.scene().unwrap();
        let before = rig.scene().message().map(str::to_owned);
        tap_spot(&mut rig.app, LauncherSpot::AddPatch);
        tap_spot(&mut rig.app, LauncherSpot::AddPatchFolder);
        run_ticks(&mut rig.app, 20);
        assert_eq!(rig.scene().message().map(str::to_owned), before);
        assert!(!rig.scene().is_importing());
    }

    #[test]
    fn a_patch_import_shows_its_dialog_and_back_stops_it() {
        let mut rig = PatchRig::new();
        rig.open_patches();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            hold: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ..FakePicker::answering(
                picked(PickedKind::Folder, "Slow"),
                vec![("Slow/MapData/a.mps".into(), b"slow".to_vec())],
            )
        });
        let hold = picker.hold.clone();
        rig.app.set_picker(picker);
        tap_spot(&mut rig.app, LauncherSpot::AddPatch);
        tap_spot(&mut rig.app, LauncherSpot::AddPatchFolder);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(LauncherScene::is_importing)
        });
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
        hold.store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| !s.is_importing())
        });
        let message = rig.scene().message().unwrap().to_owned();
        assert!(
            message.contains("cancelled") || message.starts_with("Added patch"),
            "{message}"
        );
        // Whatever happened, a cancel leaves no staging folder.
        let left: Vec<String> = std::fs::read_dir(rig.root.0.join("Patches/fixture-game"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// An audio engine that records what it is asked and reports when it is dropped.
    struct DropProbe {
        inner: wolf_core::RecordingAudio,
        dropped: std::rc::Rc<std::cell::Cell<bool>>,
    }

    impl wolf_core::AudioEngine for DropProbe {
        fn play_sound(&self, sound: &wolf_core::audio::SoundEffect) {
            self.inner.play_sound(sound);
        }
        fn play_bgm(&self, bgm: &wolf_core::BgmTrack) {
            self.inner.play_bgm(bgm);
        }
        fn stop_bgm(&self) {
            self.inner.stop_bgm();
        }
        fn play_bgs(&self, channel: i32, bgs: &wolf_core::BgmTrack) {
            self.inner.play_bgs(channel, bgs);
        }
        fn stop_bgs(&self, channel: i32) {
            self.inner.stop_bgs(channel);
        }
        fn stop_sounds(&self, channel: Option<i32>) {
            self.inner.stop_sounds(channel);
        }
    }

    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.dropped.set(true);
        }
    }

    #[test]
    fn returning_to_the_library_silences_the_game_and_releases_its_audio_engine() {
        use wolf_core::AudioEngine;
        let mut rig = rig(1, None, None);
        let recording = wolf_core::RecordingAudio::new();
        let dropped = std::rc::Rc::<std::cell::Cell<bool>>::default();
        rig.app.host.audio = Box::new(DropProbe {
            inner: recording.clone(),
            dropped: dropped.clone(),
        });
        // The session wraps the game's audio the way a started game's is, which is what held the
        // engine alive after the game ended.
        rig.app.install_settings();
        let track = wolf_core::BgmTrack::from_percents("BGM/Town.ogg".to_owned(), 100, 100);
        recording.play_bgm(&track);
        recording.play_bgs(0, &track);
        recording.play_bgs(7, &track);
        assert!(!dropped.get());

        rig.app.show_library();

        let log = recording.log();
        assert_eq!(log.bgm, None, "the music stopped");
        assert!(
            log.bgs.is_empty(),
            "every BGS channel stopped: {:?}",
            log.bgs
        );
        assert!(log.sound_stops.contains(&None), "the sound effects stopped");
        assert!(dropped.get(), "nothing keeps the audio engine alive");
        assert!(rig.app.scene().is_some(), "the library is showing");
    }

    #[test]
    fn removing_a_game_from_the_library_removes_its_patches() {
        let mut rig = PatchRig::new();
        rig.open_patches();
        rig.add_patch("English", &[("MapData/a.mps", b"p")]);
        rig.app.show_library();
        // A long press on the card, then Remove Game, asks to remove the game.
        ask_remove(&mut rig.app, 0);
        assert!(rig.scene().has_dialog(), "the remove question");
        tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
        tick_until(&mut rig.app, |app| app.remove_job.is_none());
        assert!(!rig.root.0.join("Games/Fixture Game").exists());
        assert!(!rig.root.0.join("Patches/fixture-game").exists());
    }

    #[test]
    fn a_removal_shows_a_progress_strip_without_cancel_and_ends_with_a_notice() {
        let mut rig = PatchRig::new();
        rig.app.show_library();
        ask_remove(&mut rig.app, 0);
        tap_spot(&mut rig.app, LauncherSpot::ConfirmRemove);
        // Right after the tap the strip is up, and Back and Cancel cannot stop the work.
        let scene = rig.app.scene().unwrap();
        assert!(scene.is_importing(), "the progress strip is up");
        assert!(!scene.is_import_cancellable(), "and has no Cancel button");
        assert!(rig.app.remove_job.is_some());
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        assert!(
            !rig.app.wants_exit(),
            "Back does not leave the app meanwhile"
        );
        tick_until(&mut rig.app, |app| app.remove_job.is_none());
        let scene = rig.app.scene().unwrap();
        assert!(!scene.is_importing(), "the strip is gone");
        assert!(
            scene.is_import_cancellable(),
            "the next work can be cancelled"
        );
        assert!(scene.is_notice());
        assert_eq!(
            scene.message(),
            Some("Removed New Game. Its saves are kept.")
        );
        assert!(scene.games().is_empty(), "the library was scanned again");
        assert!(!rig.root.0.join("Games/Fixture Game").exists());
    }

    // ----- saves -----

    /// Where the rig's saves of the one game are kept.
    fn saves_of(rig: &PatchRig) -> SaveStore {
        SaveStore::new(
            crate::files::saves_dir(&rig.root.0.join("internal")),
            crate::files::saves_backup_dir(&rig.root.0.join("internal")),
        )
    }

    impl PatchRig {
        /// Writes `Save/<name>` of the game.
        fn write_save(&self, name: &str, bytes: &[u8]) {
            let file = saves_of(self)
                .save_dir("fixture-game")
                .unwrap()
                .join("Save")
                .join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }

        fn read_save(&self, name: &str) -> Option<Vec<u8>> {
            let file = saves_of(self)
                .save_dir("fixture-game")
                .unwrap()
                .join("Save")
                .join(name);
            std::fs::read(file).ok()
        }

        /// Opens the first game's action sheet (unless it is up) and taps Saves Manager.
        fn open_saves(&mut self) {
            if self.scene().saves_game().is_some() {
                return;
            }
            if !self.scene().has_dialog() {
                tap_spot(&mut self.app, LauncherSpot::CardMenu(0));
            }
            tap_spot(&mut self.app, LauncherSpot::SavesRow);
        }

        /// Ticks until no work shows and a message is there that was not before.
        fn finish_task(&mut self, before: Option<String>) -> String {
            tick_until(&mut self.app, |app| {
                app.scene().is_some_and(|s| {
                    !s.is_importing() && s.message().is_some() && s.message() != before.as_deref()
                })
            });
            self.scene().message().unwrap().to_owned()
        }

        /// Imports the `files` of a folder called `name` as saves, up to the question.
        fn pick_saves(&mut self, name: &str, files: &[(&str, &[u8])]) -> Arc<FakePicker> {
            let files: Vec<(String, Vec<u8>)> = files
                .iter()
                .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec()))
                .collect();
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering(picked(PickedKind::Folder, name), files)
            });
            self.app.set_picker(picker.clone());
            tap_spot(&mut self.app, LauncherSpot::ImportSaves);
            tap_spot(&mut self.app, LauncherSpot::ImportFolder);
            picker
        }

        /// Exports through a dialog that answers `answer`; the export goes to `out`.
        fn export_to(&mut self, answer: Picked, out: &std::path::Path) -> Arc<FakePicker> {
            let picker = Arc::new(FakePicker {
                create_answer: std::sync::Mutex::new(Some(answer)),
                output: std::sync::Mutex::new(Some(out.to_owned())),
                ..FakePicker::default()
            });
            self.app.set_picker(picker.clone());
            tap_spot(&mut self.app, LauncherSpot::ExportSaves);
            picker
        }
    }

    #[test]
    fn a_library_that_keeps_no_saves_offers_none() {
        let (app, ..) = launcher(2);
        assert!(!app.scene().unwrap().saves_available());
        let rig = PatchRig::new();
        assert!(rig.scene().saves_available());
    }

    #[test]
    fn the_saves_screen_opens_on_the_summary_and_goes_back() {
        let mut rig = PatchRig::new();
        rig.open_saves();
        assert_eq!(rig.scene().saves_game(), Some(0));
        assert_eq!(rig.scene().saves_view().summary, "No saves yet");
        assert!(!rig.scene().saves_view().can_undo);
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
        assert!(!rig.scene().is_saves_open());

        rig.write_save("SaveData01.sav", b"one");
        rig.write_save("System.sav", b"sys");
        rig.open_saves();
        let summary = rig.scene().saves_view().summary.clone();
        assert!(summary.starts_with("2 saves, newest 20"), "{summary}");
    }

    #[test]
    fn exporting_writes_a_zip_with_the_saves_and_a_marker_and_says_so() {
        let mut rig = PatchRig::new();
        rig.write_save("SaveData01.sav", b"slot one");
        rig.write_save("System.sav", b"system");
        rig.open_saves();
        let out = rig.root.0.join("made.zip");
        let picker = rig.export_to(picked(PickedKind::File, "made.zip"), &out);
        let before = rig.scene().message().map(str::to_owned);
        let message = rig.finish_task(before);
        assert_eq!(message, "Saves exported (2 files).");
        let names = picker.created_names.lock().unwrap().clone();
        assert_eq!(names.len(), 1);
        let day = names[0]
            .strip_prefix("fixture-game-saves-")
            .and_then(|rest| rest.strip_suffix(".zip"))
            .unwrap_or_default();
        assert!(
            day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()),
            "{names:?}"
        );
        let archive = std::fs::read(&out).unwrap();
        assert!(archive.starts_with(b"PK"));
        for name in [
            "easywolf-saves.txt",
            "Save/SaveData01.sav",
            "Save/System.sav",
        ] {
            assert!(
                archive.windows(name.len()).any(|w| w == name.as_bytes()),
                "{name} missing from the archive"
            );
        }
        // The notice is good news, and nothing in the saves changed.
        assert_eq!(rig.read_save("System.sav"), Some(b"system".to_vec()));
    }

    #[test]
    fn a_dialog_the_player_backs_out_of_changes_and_says_nothing() {
        let mut rig = PatchRig::new();
        rig.write_save("System.sav", b"system");
        rig.open_saves();
        let out = rig.root.0.join("never.zip");
        rig.export_to(picked(PickedKind::Cancelled, ""), &out);
        for _ in 0..20 {
            tick(&mut rig.app);
        }
        assert_eq!(rig.scene().message(), None);
        assert!(!rig.scene().is_importing());
        assert!(!out.exists());
        assert!(rig.app.awaiting_create.is_none());
    }

    #[test]
    fn with_no_saves_the_dialog_is_not_even_opened() {
        let mut rig = PatchRig::new();
        rig.open_saves();
        let out = rig.root.0.join("never.zip");
        let picker = rig.export_to(picked(PickedKind::File, "never.zip"), &out);
        assert_eq!(
            rig.scene().message(),
            Some("There are no saves to export yet.")
        );
        assert!(picker.shown.lock().unwrap().is_empty());
        assert!(!out.exists());
    }

    #[test]
    fn an_export_that_cannot_open_its_document_reports_an_error() {
        let mut rig = PatchRig::new();
        rig.write_save("System.sav", b"system");
        rig.open_saves();
        let out = rig.root.0.join("made.zip");
        let picker = Arc::new(FakePicker {
            create_answer: std::sync::Mutex::new(Some(picked(PickedKind::File, "made.zip"))),
            output: std::sync::Mutex::new(Some(out.clone())),
            output_fails: std::sync::atomic::AtomicBool::new(true),
            ..FakePicker::default()
        });
        rig.app.set_picker(picker);
        tap_spot(&mut rig.app, LauncherSpot::ExportSaves);
        let message = rig.finish_task(None);
        assert!(
            message.starts_with("The saves could not be exported:"),
            "{message}"
        );
        assert!(!out.exists());
    }

    #[test]
    fn importing_asks_first_then_replaces_keeps_a_backup_and_undo_brings_it_back() {
        let mut rig = PatchRig::new();
        rig.write_save("SaveData01.sav", b"mine one");
        rig.write_save("System.sav", b"mine system");
        rig.open_saves();
        rig.pick_saves(
            "Backup",
            &[
                ("Save/SaveData01.sav", b"theirs one"),
                ("Save/SaveData02.sav", b"theirs two"),
            ],
        );
        tick_until(&mut rig.app, |app| {
            app.scene()
                .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
        });
        assert!(
            rig.scene()
                .dialog_text_for_test()
                .starts_with("Replace 2 files with the saves from Backup?"),
            "{}",
            rig.scene().dialog_text_for_test()
        );
        // Nothing changed yet.
        assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine one".to_vec()));
        assert_eq!(rig.read_save("SaveData02.sav"), None);

        tap_spot(&mut rig.app, LauncherSpot::ReplaceSaves);
        let message = rig.finish_task(None);
        assert_eq!(
            message,
            "2 files restored, your previous saves are kept (Undo last import)."
        );
        assert_eq!(
            rig.read_save("SaveData01.sav"),
            Some(b"theirs one".to_vec())
        );
        assert_eq!(
            rig.read_save("SaveData02.sav"),
            Some(b"theirs two".to_vec())
        );
        // A merge: what the pick does not hold stays.
        assert_eq!(rig.read_save("System.sav"), Some(b"mine system".to_vec()));
        assert!(rig.scene().saves_view().can_undo);
        assert!(saves_of(&rig).has_backup("fixture-game"));

        tap_spot(&mut rig.app, LauncherSpot::UndoSaves);
        assert_eq!(
            rig.scene().message(),
            Some("Your previous saves are back (2 files).")
        );
        assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine one".to_vec()));
        assert_eq!(rig.read_save("SaveData02.sav"), None);
        assert_eq!(rig.read_save("System.sav"), Some(b"mine system".to_vec()));
        assert!(!rig.scene().saves_view().can_undo);
        assert!(!saves_of(&rig).has_backup("fixture-game"));
    }

    #[test]
    fn declining_the_question_leaves_the_saves_and_makes_no_backup() {
        let mut rig = PatchRig::new();
        rig.write_save("SaveData01.sav", b"mine");
        rig.open_saves();
        rig.pick_saves("Backup", &[("Save/SaveData01.sav", b"theirs")]);
        tick_until(&mut rig.app, |app| {
            app.scene()
                .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
        });
        tap_spot(&mut rig.app, LauncherSpot::KeepSaves);
        for _ in 0..10 {
            tick(&mut rig.app);
        }
        assert!(rig.app.saves_pending.is_none());
        assert!(rig.scene().dialog_text_for_test().is_empty());
        assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));
        assert!(!saves_of(&rig).has_backup("fixture-game"));
        assert!(!rig.scene().saves_view().can_undo);
    }

    #[test]
    fn a_pick_without_saves_says_so_and_a_pick_that_is_nothing_says_what_to_pick() {
        let mut rig = PatchRig::new();
        rig.write_save("SaveData01.sav", b"mine");
        rig.open_saves();
        rig.pick_saves("Notes", &[("readme.txt", b"hi")]);
        let message = rig.finish_task(None);
        assert_eq!(message, "There are no saves in it.");
        assert!(rig.scene().dialog_text_for_test().is_empty());
        assert!(rig.app.saves_pending.is_none());
        assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));

        // A cancelled picker says nothing.
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::Cancelled, ""),
            Vec::new(),
        ));
        rig.app.set_picker(picker);
        if let Mode::Launcher(scene) = &mut rig.app.mode {
            scene.set_message(None);
        }
        tap_spot(&mut rig.app, LauncherSpot::ImportSaves);
        tap_spot(&mut rig.app, LauncherSpot::ImportFile);
        for _ in 0..10 {
            tick(&mut rig.app);
        }
        assert_eq!(rig.scene().message(), None);

        // A file that is no zip is refused in plain words.
        let picker = Arc::new(FakePicker::answering(
            picked(PickedKind::File, "notes.txt"),
            Vec::new(),
        ));
        rig.app.set_picker(picker);
        tap_spot(&mut rig.app, LauncherSpot::ImportSaves);
        tap_spot(&mut rig.app, LauncherSpot::ImportFile);
        let message = rig.finish_task(None);
        assert_eq!(
            message,
            "Pick the folder or the .zip file that holds the saves."
        );
    }

    #[test]
    fn a_pick_that_points_outside_the_save_folder_is_refused_and_nothing_changes() {
        let mut rig = PatchRig::new();
        rig.write_save("SaveData01.sav", b"mine");
        rig.open_saves();
        rig.pick_saves(
            "Evil",
            &[("Save/ok.sav", b"fine"), ("Save/../../escape.sav", b"x")],
        );
        let message = rig.finish_task(None);
        assert!(message.contains("outside the save folder"), "{message}");
        assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));
        assert_eq!(rig.read_save("ok.sav"), None);
        assert!(!saves_of(&rig).has_backup("fixture-game"));
    }

    #[test]
    fn back_stops_a_restore_and_leaves_no_staging_folder() {
        let mut rig = PatchRig::new();
        rig.write_save("SaveData01.sav", b"mine");
        rig.open_saves();
        let picker = rig.pick_saves("Slow", &[("Save/SaveData01.sav", b"theirs")]);
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| {
            app.scene()
                .is_some_and(|s| s.dialog_text_for_test().starts_with("Replace"))
        });
        tap_spot(&mut rig.app, LauncherSpot::ReplaceSaves);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(LauncherScene::is_importing)
        });
        rig.app.on_key(&back(), None, ElementState::Pressed, false);
        rig.app.on_key(&back(), None, ElementState::Released, false);
        picker
            .hold
            .store(false, std::sync::atomic::Ordering::Relaxed);
        tick_until(&mut rig.app, |app| {
            app.scene().is_some_and(|s| !s.is_importing())
        });
        let message = rig.scene().message().unwrap().to_owned();
        assert!(
            message.contains("cancelled") || message.contains("restored"),
            "{message}"
        );
        if message.contains("cancelled") {
            assert_eq!(rig.read_save("SaveData01.sav"), Some(b"mine".to_vec()));
            assert!(!saves_of(&rig).has_backup("fixture-game"));
        }
        let internal = rig.root.0.join("internal");
        for dir in [internal.join("Saves"), internal.join("SavesBackup")] {
            let left: Vec<String> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with('.'))
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
    }

    // --- the shared folder: the Settings row, the one-time question, the return to the app ---

    mod shared_folder {
        use super::*;
        use crate::location::SharedFolderState;
        use pretty_assertions::assert_eq;
        use std::cell::RefCell;
        use wolf_host::sideload::GameDescriptor;

        /// A library whose shared-folder state and games a test changes from outside.
        #[derive(Clone, Default)]
        struct Shared {
            /// The folder the player chose for the games, and whether they may choose one.
            custom: Rc<RefCell<Option<std::path::PathBuf>>>,
            can_choose: Rc<Cell<bool>>,
            state: Rc<RefCell<SharedFolderState>>,
            games: Rc<RefCell<Vec<GameDescriptor>>>,
            scans: Rc<Cell<u32>>,
            prepares: Rc<Cell<u32>>,
        }

        impl GameLibrary for Shared {
            fn scan(&mut self) -> Vec<GameDescriptor> {
                self.scans.set(self.scans.get() + 1);
                self.games.borrow().clone()
            }

            fn start(&mut self, _: &GameDescriptor) -> Result<Session, String> {
                Err("not in this test".to_owned())
            }

            fn prepare(&self) {
                self.prepares.set(self.prepares.get() + 1);
            }

            fn describe_location(&self) -> Option<String> {
                Some(match &*self.state.borrow() {
                    SharedFolderState::On(games) => format!("Shared folder: {}", games.display()),
                    _ => "App folder".to_owned(),
                })
            }

            fn shared_folder(&self) -> SharedFolderState {
                self.state.borrow().clone()
            }

            fn can_choose_games_dir(&self) -> bool {
                self.can_choose.get()
            }

            fn set_custom_games_dir(&mut self, dir: Option<std::path::PathBuf>) -> bool {
                *self.custom.borrow_mut() = dir;
                true
            }
        }

        const SHARED_GAMES: &str = "/storage/emulated/0/EasyWolf/Games";

        fn game_at(title: &str, path: &str) -> GameDescriptor {
            GameDescriptor {
                title: title.to_owned(),
                slug: title.to_lowercase().replace(' ', "-"),
                icon: None,
                source_path: path.into(),
                is_archive: false,
                engine_version: "WOLF RPG v3.50".to_owned(),
                game_version: None,
                is_installable: false,
                is_favorite: false,
            }
        }

        /// The app over `library`, with settings kept below `home` and a picker that records.
        fn app_over(library: &Shared, home: &Dest) -> (MobileApp, Arc<FakePicker>) {
            let picker = Arc::new(FakePicker::default());
            let mut app = MobileApp::launcher(Box::new(library.clone()));
            app.set_picker(picker.clone());
            app.set_settings(
                home.0.join("internal/settings.ini"),
                home.0.join("Soundfonts"),
            );
            app.on_resize(PhysicalSize::new(W, H));
            (app, picker)
        }

        fn opened(picker: &FakePicker) -> u32 {
            picker
                .settings_opened
                .load(std::sync::atomic::Ordering::Relaxed)
        }

        fn row_labels(app: &MobileApp) -> Vec<&'static str> {
            app.settings_rows()
                .unwrap()
                .iter()
                .map(|row| row.label)
                .collect()
        }

        fn shared_row(app: &MobileApp) -> String {
            app.settings_rows()
                .unwrap()
                .iter()
                .find(|row| row.label == "Shared folder")
                .map(|row| row.value.clone())
                .expect("a Shared folder row")
        }

        #[test]
        fn the_row_says_off_on_and_old_android_and_only_off_opens_the_system_page() {
            let home = Dest::new();
            let library = Shared::default();
            let (mut app, picker) = app_over(&library, &home);
            let games = std::path::PathBuf::from(SHARED_GAMES);

            for (state, value, taps) in [
                (
                    SharedFolderState::Off(games.clone()),
                    "Off, tap to allow",
                    1,
                ),
                (
                    SharedFolderState::On(games.clone()),
                    &format!("On: {SHARED_GAMES}"),
                    0,
                ),
                (
                    SharedFolderState::NeedsAndroid11,
                    "Needs Android 11 or newer",
                    0,
                ),
                (
                    SharedFolderState::Unavailable,
                    "Not available on this device",
                    0,
                ),
            ] {
                *library.state.borrow_mut() = state;
                // Back on the library: the options are built when the screen shows.
                app.show_library();
                assert_eq!(row_labels(&app), ["Soundfont", "Shared folder"]);
                assert_eq!(shared_row(&app), value);
                open_options(&mut app);
                let before = opened(&picker);
                if taps == 1 {
                    tap_option(&mut app, "Shared folder");
                } else {
                    assert!(option_index(&app, "Shared folder").is_none(), "{value}");
                    app.on_key(&back(), None, ElementState::Pressed, false);
                }
                assert_eq!(opened(&picker) - before, taps, "{value}");
                assert!(
                    !app.scene().unwrap().has_dialog(),
                    "{value}: the tap acts at once, with no dialog"
                );
            }
        }

        const TREE: &str = "content://com.android.externalstorage.documents/tree/";

        /// An app whose library lets the player choose the games folder, over a picker that
        /// answers the folder picker with `answer`.
        fn choosing_app(
            library: &Shared,
            home: &Dest,
            answer: Option<Picked>,
        ) -> (MobileApp, Arc<FakePicker>) {
            library.can_choose.set(true);
            *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
            let picker = Arc::new(FakePicker {
                answer: std::sync::Mutex::new(answer),
                external: Some("/storage/emulated/0".to_owned()),
                ..FakePicker::default()
            });
            let mut app = MobileApp::launcher(Box::new(library.clone()));
            app.set_picker(picker.clone());
            app.set_settings(
                home.0.join("internal/settings.ini"),
                home.0.join("Soundfonts"),
            );
            app.on_resize(PhysicalSize::new(W, H));
            (app, picker)
        }

        fn folder_answer(id: &str) -> Picked {
            Picked {
                kind: PickedKind::Folder,
                uri: format!("{TREE}{id}"),
                name: "Wolf".to_owned(),
            }
        }

        fn settings_text(home: &Dest) -> String {
            std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap_or_default()
        }

        #[test]
        fn the_option_appears_only_where_the_games_folder_can_be_chosen() {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
            let (app, _) = app_over(&library, &home);
            assert!(option_index(&app, "Change Shared Games Folder").is_none());
            assert!(option_index(&app, "Use the Default Games Folder").is_none());
            let (app, _) = choosing_app(&library, &home, None);
            assert!(option_index(&app, "Change Shared Games Folder").is_some());
            assert!(
                option_index(&app, "Use the Default Games Folder").is_none(),
                "nothing was chosen yet"
            );
        }

        #[test]
        fn the_picked_folder_becomes_the_games_folder_and_stays_for_the_next_run() {
            let home = Dest::new();
            let library = Shared::default();
            let (mut app, picker) = choosing_app(
                &library,
                &home,
                Some(folder_answer("primary%3AGames%2FWolf")),
            );
            let (scans, prepares) = (library.scans.get(), library.prepares.get());
            open_options(&mut app);
            tap_option(&mut app, "Change Shared Games Folder");
            assert_eq!(*picker.shown.lock().unwrap(), ["folder"]);
            tick_until(&mut app, |app| app.awaiting_pick.is_none());
            assert_eq!(
                library.custom.borrow().as_deref(),
                Some(std::path::Path::new("/storage/emulated/0/Games/Wolf"))
            );
            assert!(
                settings_text(&home).contains("shared_games_dir=/storage/emulated/0/Games/Wolf"),
                "{}",
                settings_text(&home)
            );
            assert!(library.prepares.get() > prepares, "the folder is made");
            assert!(library.scans.get() > scans, "the library is listed again");
            assert!(app.scene().unwrap().is_notice());
            // The way back is offered now.
            assert!(option_index(&app, "Use the Default Games Folder").is_some());

            // A new run of the app finds the folder again.
            let again = Shared::default();
            let (_next, _) = choosing_app(&again, &home, None);
            assert_eq!(
                again.custom.borrow().as_deref(),
                Some(std::path::Path::new("/storage/emulated/0/Games/Wolf"))
            );
        }

        #[test]
        fn the_default_folder_comes_back_with_its_option() {
            let home = Dest::new();
            let library = Shared::default();
            let (mut app, _) = choosing_app(
                &library,
                &home,
                Some(folder_answer("primary%3AGames%2FWolf")),
            );
            open_options(&mut app);
            tap_option(&mut app, "Change Shared Games Folder");
            tick_until(&mut app, |app| app.awaiting_pick.is_none());
            assert!(library.custom.borrow().is_some());
            open_options(&mut app);
            tap_option(&mut app, "Use the Default Games Folder");
            assert_eq!(*library.custom.borrow(), None);
            assert!(!settings_text(&home).contains("shared_games_dir"));
            assert!(option_index(&app, "Use the Default Games Folder").is_none());
        }

        #[test]
        fn a_folder_off_the_storage_is_said_and_changes_nothing() {
            for answer in [
                Picked {
                    kind: PickedKind::Folder,
                    uri: "content://com.android.providers.downloads.documents/tree/downloads"
                        .to_owned(),
                    name: "Download".to_owned(),
                },
                // The whole of the storage is no games folder.
                folder_answer("primary%3A"),
                Picked {
                    kind: PickedKind::File,
                    uri: "content://picked".to_owned(),
                    name: "game.zip".to_owned(),
                },
            ] {
                let home = Dest::new();
                let library = Shared::default();
                let (mut app, _) = choosing_app(&library, &home, Some(answer.clone()));
                open_options(&mut app);
                tap_option(&mut app, "Change Shared Games Folder");
                tick_until(&mut app, |app| app.awaiting_pick.is_none());
                assert!(app.scene().unwrap().message().is_some(), "{answer:?}");
                assert_eq!(*library.custom.borrow(), None, "{answer:?}");
                assert!(!settings_text(&home).contains("shared_games_dir"));
            }
        }

        #[test]
        fn backing_out_of_the_picker_changes_nothing_and_says_nothing() {
            let home = Dest::new();
            let library = Shared::default();
            let (mut app, _) = choosing_app(
                &library,
                &home,
                Some(Picked {
                    kind: PickedKind::Cancelled,
                    uri: String::new(),
                    name: String::new(),
                }),
            );
            open_options(&mut app);
            tap_option(&mut app, "Change Shared Games Folder");
            tick_until(&mut app, |app| app.awaiting_pick.is_none());
            assert_eq!(*library.custom.borrow(), None);
            assert!(app.scene().unwrap().message().is_none());
        }

        #[test]
        fn a_build_without_a_shared_folder_has_no_such_row() {
            let home = Dest::new();
            let library = Shared::default();
            let (mut app, picker) = app_over(&library, &home);
            assert_eq!(row_labels(&app), ["Soundfont"]);
            // And it asks nothing.
            app.offer_shared_folder();
            assert!(!app.scene().unwrap().has_dialog());
            assert_eq!(opened(&picker), 0);
        }

        #[test]
        fn the_question_is_shown_once_and_allow_opens_the_page() {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            let (mut app, picker) = app_over(&library, &home);
            app.offer_shared_folder();
            assert!(app.scene().unwrap().has_dialog());
            let text = app.scene().unwrap().dialog_text_for_test();
            assert!(
                text.contains("EASYWolf Storage can keep your games in"),
                "{text}"
            );
            assert_eq!(opened(&picker), 0, "nothing opens before the answer");

            tap_spot(&mut app, LauncherSpot::AllowShared);
            assert_eq!(opened(&picker), 1);
            assert!(!app.scene().unwrap().has_dialog());
            let saved = std::fs::read_to_string(home.0.join("internal/settings.ini")).unwrap();
            assert!(saved.contains("shared_folder_asked=1"), "{saved}");

            // A new run of the app does not ask again, and Settings keeps the row.
            let (mut again, picker) = app_over(&library, &home);
            again.offer_shared_folder();
            assert!(!again.scene().unwrap().has_dialog());
            assert_eq!(shared_row(&again), "Off, tap to allow");
            assert_eq!(opened(&picker), 0);
        }

        #[test]
        fn not_now_and_back_are_remembered_too_and_open_nothing() {
            for use_back in [false, true] {
                let home = Dest::new();
                let library = Shared::default();
                *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
                let (mut app, picker) = app_over(&library, &home);
                app.offer_shared_folder();
                if use_back {
                    app.on_key(&back(), None, ElementState::Pressed, false);
                } else {
                    tap_spot(&mut app, LauncherSpot::SkipShared);
                }
                run_ticks(&mut app, 2);
                assert!(!app.scene().unwrap().has_dialog());
                assert!(!app.exit_requested(), "Back closed the question only");
                assert_eq!(opened(&picker), 0);

                let (mut again, _) = app_over(&library, &home);
                again.offer_shared_folder();
                assert!(!again.scene().unwrap().has_dialog(), "back: {use_back}");
                assert_eq!(shared_row(&again), "Off, tap to allow");
            }
        }

        #[test]
        fn nothing_is_asked_where_access_is_on_or_the_device_cannot_have_it() {
            for state in [
                SharedFolderState::On(SHARED_GAMES.into()),
                SharedFolderState::NeedsAndroid11,
                SharedFolderState::Unavailable,
                SharedFolderState::Hidden,
            ] {
                let home = Dest::new();
                let library = Shared::default();
                *library.state.borrow_mut() = state.clone();
                let (mut app, _) = app_over(&library, &home);
                app.offer_shared_folder();
                assert!(!app.scene().unwrap().has_dialog(), "{state:?}");
            }
        }

        #[test]
        fn coming_back_with_access_newly_granted_rescans_and_prepares_once() {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            let (mut app, _) = app_over(&library, &home);
            assert!(app.scene().unwrap().games().is_empty());
            let scans = library.scans.get();

            // The player allowed access in the system's page; a game lies in the shared folder.
            library.games.borrow_mut().push(game_at(
                "Hand Copied",
                &format!("{SHARED_GAMES}/Hand Copied"),
            ));
            *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
            app.on_focus(true);
            assert_eq!(library.scans.get(), scans + 1);
            assert_eq!(
                library.prepares.get(),
                1,
                "the folders are made when it is granted"
            );
            assert_eq!(app.scene().unwrap().games().len(), 1);

            // Nothing changed: no new scan on the next focus gain.
            app.on_focus(true);
            assert_eq!(library.scans.get(), scans + 1);

            // Revoked: the shared game is hidden again.
            library.games.borrow_mut().clear();
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            app.on_focus(true);
            assert_eq!(library.scans.get(), scans + 2);
            assert!(app.scene().unwrap().games().is_empty());
        }

        #[test]
        fn the_settings_row_follows_the_permission_when_the_app_comes_back() {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            let (mut app, _) = app_over(&library, &home);
            assert_eq!(shared_row(&app), "Off, tap to allow");
            open_options(&mut app);
            assert!(option_index(&app, "Shared folder").is_some());
            *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
            app.on_focus(true);
            assert_eq!(shared_row(&app), format!("On: {SHARED_GAMES}"));
            assert!(app.scene().unwrap().has_dialog(), "the sheet stays");
            assert!(
                option_index(&app, "Shared folder").is_none(),
                "nothing is left to allow"
            );
        }

        #[test]
        fn the_steps_a_resume_takes_read_the_permission_and_list_the_games_again() {
            let home = Dest::new();
            let library = Shared::default();
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            let (mut app, _) = app_over(&library, &home);
            library.games.borrow_mut().push(game_at(
                "Hand Copied",
                &format!("{SHARED_GAMES}/Hand Copied"),
            ));
            *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
            // `resume` needs a window; the steps it takes are run here.
            assert!(app.sync_shared_folder());
            app.refresh_games();
            assert_eq!(app.scene().unwrap().games().len(), 1);
            assert_eq!(library.prepares.get(), 1);
        }

        #[test]
        fn the_hint_the_add_dialog_and_the_removal_name_the_shared_folder_only_while_it_is_on() {
            let home = Dest::new();
            let library = Shared::default();
            library.games.borrow_mut().push(game_at(
                "Shared Game",
                &format!("{SHARED_GAMES}/Shared Game"),
            ));
            library.games.borrow_mut().push(game_at(
                "Own Game",
                "/storage/emulated/0/Android/data/x/files/Games/Own Game",
            ));
            *library.state.borrow_mut() = SharedFolderState::On(SHARED_GAMES.into());
            let (mut app, _) = app_over(&library, &home);
            app.show_library();
            let titles: Vec<String> = app
                .scene()
                .unwrap()
                .games()
                .iter()
                .map(|g| g.title.clone())
                .collect();
            assert_eq!(
                titles,
                ["Shared Game", "Own Game"],
                "the fake lists in its order, which the cards sort by title"
            );

            tap_add(&mut app);
            let text = app.scene().unwrap().dialog_text_for_test();
            assert!(
                text.contains(&format!("Shared folder: {SHARED_GAMES}")),
                "{text}"
            );
            app.on_key(&back(), None, ElementState::Pressed, false);
            assert!(!app.scene().unwrap().has_dialog());

            ask_remove(&mut app, 1);
            let text = app.scene().unwrap().dialog_text_for_test();
            assert!(text.contains("from shared storage"), "{text}");
            assert!(
                text.replace(' ', "")
                    .contains(&format!("{SHARED_GAMES}/SharedGame")),
                "{text}"
            );
            tap_spot(&mut app, LauncherSpot::CancelRemove);

            ask_remove(&mut app, 0);
            let text = app.scene().unwrap().dialog_text_for_test();
            assert!(
                text.contains("deletes the game's files from the app"),
                "{text}"
            );
            tap_spot(&mut app, LauncherSpot::CancelRemove);

            // Access off: the old words for every game, and no mention of the shared folder.
            *library.state.borrow_mut() = SharedFolderState::Off(SHARED_GAMES.into());
            app.on_focus(true);
            tap_add(&mut app);
            assert!(
                !app.scene()
                    .unwrap()
                    .dialog_text_for_test()
                    .contains("Shared folder")
            );
        }

        /// A real library of the default build: the app folders, no shared folder anywhere.
        #[test]
        fn the_default_builds_library_has_no_shared_folder_row_and_asks_nothing() {
            let root = Dest::new();
            let library = crate::library::DiskLibrary {
                location: Box::new(crate::location::AppFolders::new(Some(root.0.clone()))),
                key_file: None,
                legacy: None,
                saves_root: Some(root.0.join("internal")),
                with_audio: false,
                registry: Rc::default(),
                soundfonts: crate::midi::SoundFontPlan::default(),
                patches: None,
            };
            let mut app = MobileApp::launcher(Box::new(library));
            app.set_settings(
                root.0.join("internal/settings.ini"),
                root.0.join("Soundfonts"),
            );
            app.on_resize(PhysicalSize::new(W, H));
            app.offer_shared_folder();
            assert!(!app.scene().unwrap().has_dialog());
            assert_eq!(row_labels(&app), ["Soundfont"]);
            assert_eq!(app.settings_rows().unwrap()[0].value, "Built-in (microGM)");
        }

        /// The storage build's real location over temp folders, with the access flipped by the
        /// test as the system's page would.
        #[cfg(feature = "all-files")]
        #[test]
        fn a_game_copied_into_the_shared_folder_appears_when_the_app_comes_back_with_access() {
            use crate::location::test_support::FakeAccess;
            use crate::location::{AppFolders, SharedFolder};

            let root = Dest::new();
            let access = Rc::new(Cell::new(false));
            let library = crate::library::DiskLibrary {
                location: Box::new(SharedFolder::new(
                    AppFolders::new(Some(root.0.join("app"))),
                    Some(root.0.join("sd/EasyWolf")),
                    Box::new(FakeAccess {
                        sdk: 34,
                        granted: access.clone(),
                    }),
                )),
                key_file: None,
                legacy: None,
                saves_root: Some(root.0.join("internal")),
                with_audio: false,
                registry: Rc::default(),
                soundfonts: crate::midi::SoundFontPlan::default(),
                patches: None,
            };
            // A file manager put a game there while the access was off.
            let game_dir = root.0.join("sd/EasyWolf/Games/Hand Copied/Data/BasicData");
            std::fs::create_dir_all(&game_dir).unwrap();
            std::fs::write(game_dir.join("Game.dat"), game_dat()).unwrap();

            let mut app = MobileApp::launcher(Box::new(library));
            app.set_settings(
                root.0.join("internal/settings.ini"),
                root.0.join("Soundfonts"),
            );
            app.on_resize(PhysicalSize::new(W, H));
            assert!(app.scene().unwrap().games().is_empty());
            app.offer_shared_folder();
            assert!(
                app.scene().unwrap().has_dialog(),
                "access is off: asked once"
            );
            tap_spot(&mut app, LauncherSpot::SkipShared);

            access.set(true);
            app.on_focus(true);
            let games = app.scene().unwrap().games();
            assert_eq!(games.len(), 1);
            assert!(
                games[0]
                    .source_path
                    .ends_with("sd/EasyWolf/Games/Hand Copied")
            );
            assert!(
                root.0.join("sd/EasyWolf/.nomedia").is_file(),
                "the marker was made"
            );
            assert_eq!(
                shared_row(&app),
                format!("On: {}", root.0.join("sd/EasyWolf/Games").display())
            );

            access.set(false);
            app.show_library();
            app.on_focus(true);
            assert!(app.scene().unwrap().games().is_empty());
            assert!(
                game_dir.join("Game.dat").is_file(),
                "revoking deleted nothing"
            );
        }
    }

    /// The player's settings in the running game: the saved file shapes the gamepad, the gear
    /// opens the modal that freezes the game, and an edit is written back.
    mod settings_wiring {
        use super::*;
        use crate::input::HudLayout;
        use pretty_assertions::assert_eq;
        use wolf_host::{ModalSpot, PadLayout};

        /// A game-mode app whose settings file holds `text` (none: no file yet).
        fn app_with(text: Option<&str>) -> (MobileApp, Dest) {
            let dest = Dest::new();
            let file = dest.0.join("settings.ini");
            if let Some(text) = text {
                std::fs::write(&file, text).unwrap();
            }
            let mut app = app();
            app.set_settings(file, dest.0.join("Soundfonts"));
            (app, dest)
        }

        /// Opens the game's settings the way a phone does: with the system Back button.
        fn tap_gear(app: &mut MobileApp, _id: u64) {
            let back = Key::Named(NamedKey::BrowserBack);
            app.on_key(&back, None, ElementState::Pressed, false);
            app.on_key(&back, None, ElementState::Released, false);
        }

        /// Where `spot` of the open modal is on the screen.
        fn spot(app: &mut MobileApp, spot: ModalSpot) -> (f64, f64) {
            let (x, y) = app
                .session
                .modal_spot(W, H, spot)
                .expect("the modal is open");
            (f64::from(x), f64::from(y))
        }

        /// Taps the modal's "Return to Launcher" button with finger `id`.
        fn tap_launcher_button(app: &mut MobileApp, id: u64) {
            let (x, y) = spot(app, ModalSpot::Return);
            app.on_touch(id, TouchPhase::Started, x, y);
            app.on_touch(id, TouchPhase::Ended, x, y);
        }

        #[test]
        fn return_to_launcher_ends_the_game_for_the_rescanned_library() {
            let (mut app, _, scans) = launcher(2);
            tap_card(&mut app, 0);
            assert!(!app.is_launcher());
            tap_gear(&mut app, 1);
            assert!(app.session.is_open());
            tap_launcher_button(&mut app, 2);
            assert!(app.is_launcher());
            assert!(!app.session.is_open());
            assert_eq!(scans.get(), 2);
            assert!(app.scene().is_some_and(|scene| scene.games().len() == 2));
        }

        #[test]
        fn return_to_launcher_without_a_library_only_closes_the_modal() {
            let (mut app, _kept) = app_with(None);
            tap_gear(&mut app, 1);
            assert!(app.session.is_open());
            tap_launcher_button(&mut app, 2);
            assert!(!app.session.is_open());
            assert!(!app.is_launcher());
            // The request was spent: the next modal does not return anywhere either.
            assert!(!app.session.take_return_to_launcher());
        }

        #[test]
        fn the_saved_gamepad_shapes_the_controls_the_game_starts_with() {
            let (right, _kept) = app_with(None);
            let (left, _kept2) = app_with(Some("left_handed=true\n"));
            let options = PadOptions {
                left_handed: true,
                ..PadOptions::default()
            };
            assert_eq!(
                right.tracker().layout(),
                &HudLayout::with_options(W, H, &PadOptions::default())
            );
            assert_eq!(
                left.tracker().layout(),
                &HudLayout::with_options(W, H, &options)
            );
            assert_ne!(left.tracker().layout(), right.tracker().layout());
        }

        #[test]
        fn settings_changed_outside_the_modal_reach_the_pad_on_the_next_tick() {
            let (mut app, _kept) = app_with(None);
            let wanted = PlayerSettings {
                pad_opacity: 0.9,
                pad_scale: 1.3,
                left_handed: true,
                pad_layout: PadLayout::Classic,
                ..app.player_settings().clone()
            };
            app.session.adopt(wanted.clone());
            // Nothing has applied them yet.
            assert_eq!(app.tracker().options(), &PadOptions::default());
            tick(&mut app);
            assert_eq!(app.tracker().options(), &PadOptions::from_settings(&wanted));
            assert_eq!(
                app.tracker().layout(),
                &HudLayout::with_options(W, H, &PadOptions::from_settings(&wanted))
            );
            assert!(app.tracker().shows_controls());
            // And back, again by the tick alone.
            app.session.adopt(PlayerSettings {
                pad_layout: PadLayout::Off,
                ..wanted
            });
            tick(&mut app);
            assert!(!app.tracker().shows_controls());
        }

        #[test]
        fn the_ticks_feed_the_frame_rate_and_the_tick_time_of_the_overlay() {
            let (mut app, _kept) = app_with(None);
            assert_eq!(app.host().overlay_stats(false).fps, 0.0);
            // Longer than the host's half-second measuring window.
            for _ in 0..(app.fps * 3 / 2) {
                tick(&mut app);
            }
            let fps = app.host().overlay_stats(false).fps;
            assert!(
                (fps - app.fps as f32).abs() < app.fps as f32 * 0.2,
                "{fps} fps at {} ticks per second",
                app.fps
            );
        }

        #[test]
        fn the_ui_font_reaches_the_overlay_and_comes_off_again() {
            let (mut app, _kept) = app_with(None);
            let face = Arc::new(
                fontdue::Font::from_bytes(
                    wolf_render::test_font::synthetic_font("Test Sans"),
                    fontdue::FontSettings::default(),
                )
                .unwrap(),
            );
            assert!(app.session.font().is_none());
            app.set_ui_font(Some(face));
            assert!(app.session.font().is_some() && app.ui_font.is_some());
            assert!(
                std::mem::take(&mut app.overlay_dirty),
                "the overlay is redrawn"
            );
            app.set_ui_font(None);
            assert!(app.session.font().is_none() && app.ui_font.is_none());
        }

        #[test]
        fn the_scale_mode_decides_where_a_touch_lands_on_the_game() {
            use wolf_host::ScaleMode;
            let (mut app, _kept) = app_with(None);
            app.host.render();
            let game_width = f64::from(app.host().framebuffer.width);
            let inside = |app: &MobileApp, x: f64, y: f64| app.map_point(x, y).unwrap().inside;
            // The game on 2400 x 1080 by aspect: the sides are black bars.
            assert!(!inside(&app, 100.0, 500.0));
            let wanted = |app: &MobileApp, scale_mode| PlayerSettings {
                scale_mode,
                ..app.player_settings().clone()
            };
            let stretch = wanted(&app, ScaleMode::Stretch);
            app.session.adopt(stretch);
            let point = app.map_point(100.0, 500.0).unwrap();
            assert!(point.inside, "the game fills the screen");
            assert_eq!(
                f64::from(point.position.0),
                (100.0 / 2400.0 * game_width).floor()
            );
            // Whole multiples: 2x leaves 560 pixels at each side.
            let integer = wanted(&app, ScaleMode::IntegerScale);
            app.session.adopt(integer);
            assert!(!inside(&app, 559.0, 500.0));
            assert!(inside(&app, 560.5, 500.0));
        }

        #[test]
        fn the_portrait_position_decides_where_a_touch_lands_on_the_game() {
            use wolf_host::PortraitPosition;
            let (mut app, _kept) = app_with(None);
            app.on_resize(PhysicalSize::new(1060, 2376));
            app.host.render();
            let inside = |app: &MobileApp, y: f64| app.map_point(530.0, y).unwrap().inside;
            // Top (the default): 2 % of 2376 is 48 px of margin, then the game, 795 px high.
            assert_eq!(
                app.player_settings().portrait_position,
                PortraitPosition::Top
            );
            assert!(!inside(&app, 40.0) && inside(&app, 50.0) && inside(&app, 840.0));
            assert!(!inside(&app, 850.0), "the deck below is not the game");
            let centered = PlayerSettings {
                portrait_position: PortraitPosition::Center,
                ..app.player_settings().clone()
            };
            app.session.adopt(centered);
            assert!(!inside(&app, 50.0) && !inside(&app, 780.0));
            assert!(inside(&app, 800.0) && inside(&app, 1580.0));
            assert!(!inside(&app, 1590.0));
        }

        #[test]
        fn opacity_size_and_layout_follow_the_settings() {
            let (app, _kept) = app_with(Some("pad_opacity=1.0\npad_scale=1.5\npad_layout=off\n"));
            let options = app.tracker().options();
            assert_eq!(options.opacity, 1.0);
            assert_eq!(options.scale, 1.5);
            assert_eq!(options.layout, PadLayout::Off);
            assert!(!app.tracker().shows_controls());
        }

        #[test]
        fn the_directional_style_follows_the_settings() {
            use wolf_host::DpadStyle;
            let (app, _kept) = app_with(None);
            assert_eq!(app.tracker().options().style, DpadStyle::Cross4Way);
            for (text, style) in [
                ("octagon_8way", DpadStyle::Octagon8Way),
                ("8way", DpadStyle::Octagon8Way),
                ("joystick", DpadStyle::Joystick),
                ("dynamic_joystick", DpadStyle::DynamicJoystick),
            ] {
                let (app, _kept) = app_with(Some(&format!("dpad_style={text}\n")));
                assert_eq!(app.tracker().options().style, style, "{text}");
                assert_eq!(
                    app.tracker().shows_dpad(),
                    style != DpadStyle::DynamicJoystick
                );
            }
        }

        #[test]
        fn the_haptics_setting_decides_whether_a_tick_buzzes() {
            let (on, _kept) = app_with(None);
            let (off, _kept2) = app_with(Some("haptics=false\n"));
            assert!(crate::haptics::wants_buzz(1, on.player_settings().haptics));
            assert!(!crate::haptics::wants_buzz(
                1,
                off.player_settings().haptics
            ));
        }

        #[test]
        fn the_gear_opens_the_modal_and_the_game_stands_still() {
            let (mut app, _kept) = app_with(None);
            assert!(!app.session.is_open());
            tap_gear(&mut app, 1);
            assert!(app.session.is_open());
            assert!(app.overlay_dirty);
            let before = app.host().tick_count;
            for _ in 0..5 {
                assert_eq!(tick(&mut app).ticks, 0);
            }
            assert_eq!(app.host().tick_count, before);
            // Back closes it and the game runs again.
            app.on_key(
                &Key::Named(NamedKey::BrowserBack),
                None,
                ElementState::Pressed,
                false,
            );
            assert!(!app.session.is_open());
            assert!(tick(&mut app).ticks > 0);
        }

        #[test]
        fn touches_on_the_modal_never_reach_the_game() {
            let (mut app, _kept) = app_with(None);
            tap_gear(&mut app, 1);
            // A finger down on the modal, anywhere.
            app.on_touch(2, TouchPhase::Started, 100.0, 100.0);
            assert!(app.game_fingers.is_empty());
            assert!(!app.pointer.mouse().left);
            app.on_touch(2, TouchPhase::Ended, 100.0, 100.0);
            assert!(app.game_fingers.is_empty());
        }

        #[test]
        fn the_top_right_corner_of_a_game_is_the_games_and_draws_no_gear() {
            let (mut app, _kept) = app_with(None);
            let (x, y) = (f64::from(W) - 30.0, 30.0);
            app.on_touch(1, TouchPhase::Started, x, y);
            assert!(!app.session.is_open(), "no gear to press");
            assert!(!app.game_fingers.is_empty(), "the touch is the game's");
            app.on_touch(1, TouchPhase::Ended, x, y);
            assert!(!app.session.is_open());
        }

        #[test]
        fn a_game_opens_its_settings_as_a_drawer_and_the_library_by_its_width() {
            let (mut library, _, _) = launcher(2);
            assert_eq!(
                library.session.presentation(),
                SettingsPresentation::CenteredModal
            );
            tap_card(&mut library, 0);
            assert_eq!(
                library.session.presentation(),
                SettingsPresentation::SideDrawer,
                "a game started from the library"
            );
            // The library is wide enough on this landscape screen to open its settings as a
            // drawer too ...
            library.show_library();
            assert_eq!(
                library.session.presentation(),
                SettingsPresentation::SideDrawer,
                "and back in the library on a wide screen"
            );
            // ... and a dialog on a narrow portrait one.
            library.on_resize(PhysicalSize::new(H, W));
            library.show_library();
            assert_eq!(
                library.session.presentation(),
                SettingsPresentation::CenteredModal,
                "and back in the library on a narrow screen"
            );
        }

        #[test]
        fn f2_opens_the_modal_from_a_keyboard() {
            let (mut app, _kept) = app_with(None);
            let f2 = Key::Named(NamedKey::F2);
            app.on_key(&f2, None, ElementState::Pressed, false);
            assert!(app.session.is_open());
            app.on_key(&f2, None, ElementState::Pressed, false);
            assert!(!app.session.is_open());
        }

        #[test]
        fn an_edit_is_written_to_the_file_and_read_back() {
            let (mut app, dest) = app_with(None);
            let file = dest.0.join("settings.ini");
            assert!(!file.exists());
            app.on_key(
                &Key::Named(NamedKey::F2),
                None,
                ElementState::Pressed,
                false,
            );
            // Reset-to-defaults changes nothing on a fresh app; edit a toggle instead: the
            // first row is the pad layout, a choice that Right moves on.
            app.on_key(
                &Key::Named(NamedKey::ArrowRight),
                None,
                ElementState::Pressed,
                false,
            );
            let edited = app.player_settings().clone();
            assert_ne!(edited, PlayerSettings::default());
            let saved = PlayerSettings::load(&file);
            assert_eq!(saved.pad_layout, edited.pad_layout);
            // The gamepad follows at once.
            assert_eq!(app.tracker().options().layout, edited.pad_layout);
        }

        #[test]
        fn a_finger_that_slides_off_a_switch_edits_nothing_and_a_tap_flips_it_once() {
            let (mut app, _kept) = app_with(None);
            tap_gear(&mut app, 1);
            let (x, y) = spot(&mut app, ModalSpot::LeftHanded);
            // Pressed on the switch, the finger slides away and lifts elsewhere on the card.
            app.on_touch(2, TouchPhase::Started, x, y);
            assert!(
                !app.player_settings().left_handed,
                "a press alone flips nothing"
            );
            for step in 0..31 {
                app.on_touch(2, TouchPhase::Moved, x - 8.0 * f64::from(step), y);
            }
            app.on_touch(2, TouchPhase::Ended, x - 240.0, y);
            assert_eq!(app.player_settings(), &PlayerSettings::default());
            assert!(app.modal_fingers.is_empty());
            assert!(app.session.is_open(), "moving never closes the modal");
            // A tap flips it once.
            app.on_touch(3, TouchPhase::Started, x, y);
            app.on_touch(3, TouchPhase::Ended, x, y);
            assert!(app.player_settings().left_handed);
        }

        #[test]
        fn a_finger_dragged_along_a_slider_sets_it_and_a_press_does_not_repeat() {
            let (mut app, _kept) = app_with(None);
            tap_gear(&mut app, 1);
            let (left, y) = spot(&mut app, ModalSpot::OpacityLeft);
            let (right, _) = spot(&mut app, ModalSpot::OpacityRight);
            app.on_touch(2, TouchPhase::Started, left, y);
            // The page scrolls, and a scrolling page holds a press back for a moment (to tell a
            // drag of the page from a touch of a control): a finger rests that long before it moves.
            std::thread::sleep(Duration::from_millis(150));
            tick(&mut app);
            // A finger moves in many small steps, as the touch screen reports it.
            let mut at = left;
            while at < right + 60.0 {
                at += 20.0;
                app.on_touch(2, TouchPhase::Moved, at, y);
            }
            assert_eq!(app.player_settings().pad_opacity, 1.0);
            app.on_touch(2, TouchPhase::Moved, left - 60.0, y);
            assert_eq!(app.player_settings().pad_opacity, 0.1);
            app.on_touch(2, TouchPhase::Ended, left - 60.0, y);
            assert!(
                !app.session.has_unsaved(),
                "the edit was saved once, at lift"
            );
        }

        #[test]
        fn lifting_the_finger_from_the_modal_leaves_nothing_unsaved() {
            let (mut app, _kept) = app_with(None);
            tap_gear(&mut app, 1);
            let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 2.0);
            app.on_touch(2, TouchPhase::Started, x, y);
            app.on_touch(2, TouchPhase::Moved, x + 40.0, y);
            app.on_touch(2, TouchPhase::Ended, x + 40.0, y);
            assert!(app.modal_fingers.is_empty());
            assert!(!app.session.has_unsaved());
        }
    }
}
