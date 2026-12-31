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
use wolf_host::own_saves::OwnSaves;
use wolf_host::{
    AssetLoader, EngineHost, EntryKey, FixedTimestep, GameFiles, HudMode, MappedPoint,
    MemoryPressureLevel, PlayerSettings, PointerInput, SettingsNav, SpeechEngine,
};
use wolf_host_ui::{
    InputHintMode, PlayPanelKind, SettingsContext, SettingsPresentation, SettingsSession,
};

use wolf_host::pack_config::{SettingsPolicy, TargetPlatform};

use crate::audio::UiAudio;
use crate::gpu::{LOCKED_GAME_FRAME_RATE_HZ, NO_FRAME_RATE_PREFERENCE_HZ};
use wolf_host::perf_hint::PerformanceHint;

/// The frames per second a game runs at: the frame its work is reported against (ADPF).
const GAME_FRAME_RATE: u32 = 60;
use crate::hardware_keys::{HardwareKeys, StickDirection, StickSteps, is_pad_start, merge, pad};
use crate::importer::{
    DuplicateChoice, DuplicateMatch, ExistingGame, ImportJob, PatchJob, Placement, RemoveJob,
    patch_name_for, plan_for,
};
use crate::input::{
    DpadDirections, EntryButton, HudLayout, PadMode, PadOptions, TouchControl, TouchTracker,
};
use crate::launcher_scene::{LauncherEvent, LauncherScene, OptionRow, PatchRow, SavesView};
use crate::library::{GameLibrary, Session};
use crate::location::SharedFolderState;
use crate::picker::{Picked, PickedKind, Picker};
use crate::preferences::{SettingsStore, shared_folder_row};
use crate::presenter::{Presenter, PresenterError};
use crate::saves_jobs::{
    ExportDetails, SavesExportJob, SavesImportJob, SavesPlanJob, export_file_name, saves_pick_name,
};
use crate::soundfonts::{SoundFontError, SoundFontJob, is_soundfont_name};
use crate::speech::SharedSpeech;
use wolf_host::calendar::Civil;
use wolf_host::import::ImportError;
use wolf_host::library::{AudioHandle, CheckJob, NoAudioHandle, Shelved};
use wolf_host::pacing::{PacingStats, PresentTimes, TickBatch};
use wolf_host::saves::{SaveError, SaveStore};
use wolf_host::scaler::Viewport;
use wolf_host::ui_feedback::UiCue;
use wolf_host::winit_keys::entry_key;
use wolf_host::{PatchError, PatchStore};
use wolf_render::HudKey;

mod controls;
mod editor_run;
mod figures;
mod jobs;
mod launcher;
mod lifecycle;
mod orientation;
#[cfg(test)]
mod policy_tests;
mod recheck;
mod render;
mod saves;
mod settings;
mod shortcuts;
#[cfg(test)]
mod start_tests;
#[cfg(test)]
mod tests;
mod touch;
mod touch_editor;
#[cfg(test)]
mod ui_cue_tests;
mod ui_cues;

use editor_run::EditorRun;
use jobs::*;
pub use lifecycle::memory_pressure_for_trim_level;
use lifecycle::*;
use render::*;
use touch::*;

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

/// The frames the developer HUD's pacing line is measured over: a few seconds.
const PACING_FRAMES: usize = 240;

/// What the app shows: a running game, or the library to pick one from.
enum Mode {
    Game,
    Launcher(Box<LauncherScene>),
}

/// The game whose overrides of the settings the modal edits, or the running game: where its
/// overrides are kept. The modal edits them only when the library keeps a file for the game.
#[derive(Debug, Clone)]
struct GameScope {
    title: String,
    slug: String,
    file: PathBuf,
}

/// A game being read on a worker thread ([`MobileApp::start_game`]), with what the app needs to
/// begin it once it is read: the game's settings scope and what is known of its controls.
struct StartGameJob {
    job: wolf_host::library::StartJob,
    game: wolf_host::sideload::GameDescriptor,
    scope: Option<GameScope>,
    known: Option<wolf_core::KeyRequirements>,
}

/// The settings of a touch screen, before a packaged game's manifest has its say.
fn touch_session() -> SettingsSession {
    // The touch screen has always assisted taps; the defaults keep that on every target. A
    // packaged game's manifest comes later ([`MobileApp::set_policy`]).
    let mut session = SettingsSession::with_policy(
        PlayerSettings {
            tap_assist: true,
            ..PlayerSettings::default()
        },
        SettingsPolicy::unpackaged(TargetPlatform::Android),
    );
    session.set_soft_keyboard(true);
    session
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
    frozen_frame_for: Option<FrameFor>,
    /// At least one tick of the running game has been simulated: until then the host shows its
    /// state before `Update()`, which Game.exe never presents. Cleared whenever a game begins.
    has_stepped: bool,
    /// When the running game's last frame was drawn: what camera smoothing moves on by, and
    /// what paces the frames between ticks. `None` while it stands still.
    last_render: Option<Instant>,
    fps: u32,
    timestep: FixedTimestep,
    presenter: Option<Presenter>,
    /// Pauses the host's audio while the activity is in the background.
    audio: Box<dyn AudioHandle>,
    mode: Mode,
    /// The games to pick from, when the app has a library.
    library: Option<Box<dyn GameLibrary>>,
    /// The check of the library running in the background.
    check: Option<CheckJob>,
    /// What a finished check found, until the screen can take it.
    checked: Option<Shelved>,
    /// The games were read while the app was being built: nothing to check yet.
    just_listed: bool,
    /// The system's file picker, which adds games to the library.
    picker: Option<Arc<dyn Picker>>,
    /// The picker is open for this purpose: its answer is polled for.
    awaiting_pick: Option<PickPurpose>,
    /// The request for the newest release that is under way, answered with its text.
    update_check: wolf_host::update_check::UpdateCheck,
    /// The game being copied into the library, if any.
    import: Option<ImportJob>,
    /// The hand-placed `.7z` / `.rar` the running import unpacks; once it is unpacked, the
    /// archive the player is asked about deleting.
    pending_archive_cleanup: Option<std::path::PathBuf>,
    /// What the running import was started from, kept to start it again once the player answered
    /// the question about a game that is in the library already.
    import_request: Option<ImportRequest>,
    /// The question about a duplicate that is up: the import it stopped and what it found.
    pending_duplicate: Option<PendingDuplicate>,
    /// The game of this slug is being unpacked in place from its `.zip`: its "new" mark stays as
    /// it was, and the player is asked about the `.zip` when it is done.
    pending_extract_preserve_new: Option<String>,
    /// The running import replaces a game of the library: the game is not new for it.
    import_replacing: bool,
    /// The game the notification of the import (`NOTIFICATION_IMPORT`) says was added while the
    /// app was away; the notification stays until that game is started or removed.
    notification_import_slug: Option<String>,
    /// An import that failed or was cancelled while the app was away left its notification: it
    /// goes once the library is in front of the player again.
    pending_clear_import_on_launcher: bool,
    /// The same for the notification of a removal that ended while the app was away.
    pending_clear_remove_on_launcher: bool,
    /// The slug of the game being removed in the background; it cannot be starred or edited.
    active_remove_slug: Option<String>,
    /// The window has the focus (the app is in front of the player).
    window_focused: bool,
    /// The game being read on a worker thread before it begins, if any.
    start_job: Option<StartGameJob>,
    /// The library's slug and title of the game that runs, when it came from the library.
    running_game: Option<(String, String)>,
    /// The game a home screen shortcut asked for, not yet opened.
    shortcut_wanted: Option<String>,
    /// The game to leave the running one for, while the player is asked.
    switch_to: Option<String>,
    /// What the activity was last told the screen shows, for its orientation.
    orientation_shown: Option<orientation::Shown>,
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
    /// The game (its slug) the player is asked about the saves it came with.
    own_saves_asked: Option<(String, OwnSaves)>,
    /// The game to start once the saves it came with are in.
    own_saves_start: Option<String>,
    /// The saves being written to a document, if any.
    saves_export: Option<SavesExportJob>,
    /// The player's settings, when the app can keep them.
    settings: Option<SettingsStore>,
    /// The SoundFont being checked and copied, if any.
    soundfont_job: Option<SoundFontJob>,
    /// The library's shared folder as it was last looked at: a change (the player allowed or
    /// revoked All files access in the system's settings) makes the library scan again.
    shared_state: SharedFolderState,
    /// The fingers down on the game itself, not on a control.
    game_fingers: HashSet<u64>,
    /// The finger on the game that may steer as an invisible joystick, while the gamepad is
    /// hidden.
    map_stick: Option<MapStick>,
    /// Ticks that two fingers have rested on the game.
    long_press_ticks: u32,
    /// Back was pressed on the library: the app ends.
    exit_requested: bool,
    /// Hides the system bars again ([`crate::system_ui`]); run at start, on
    /// focus gain, on resume and when the screen changes size.
    system_ui: Option<Box<dyn Fn()>>,
    /// How far a display cutout reaches down from the window's top, in pixels
    /// ([`crate::system_ui::safe_inset_top`]); read with the bars.
    /// Reads the device's language again ([`Self::set_locale`]).
    follow_locale: Option<Box<dyn Fn()>>,
    /// True once the activity is being destroyed ([`Self::set_activity_ending`]).
    activity_ending: Option<Box<dyn Fn() -> bool>>,
    safe_top: Option<Box<dyn Fn() -> u32>>,
    /// Keeps the screen on or lets it sleep ([`crate::system_ui::set_keep_screen_on`]); run when
    /// what the pack and the screen ask for changes.
    keep_screen_on: Option<Box<dyn Fn(bool)>>,
    /// What `keep_screen_on` was last told, so it runs only on a change.
    keep_screen_on_applied: Option<bool>,
    /// Buzzes the vibrator once ([`crate::haptics`]); run when ticks of the touch selection
    /// were made.
    haptics: Option<Box<dyn Fn()>>,
    /// Feels a UI cue of the library or the settings modal ([`crate::haptics::play`]); run for the
    /// strongest cue of a frame while the player's haptics setting is on.
    ui_haptics: Option<Box<dyn Fn(UiCue)>>,
    /// Where the UI cues are heard: the library has no game, so no stream of its own.
    ui_audio: UiAudio,
    /// The synthetic voice of command 122's `<<MS_VOICE_PLAY` ([`crate::speech`]), installed in
    /// the host of every game.
    speech: Option<Rc<dyn SpeechEngine>>,
    /// The player's settings as the game applies them, and the in-game modal that edits them
    ///: the gear opens it, the game stands still while it is open.
    session: SettingsSession,
    /// The game whose overrides `session` edits while its context is [`SettingsContext::Game`]:
    /// the running game, or the one whose "Game Settings" the library opened.
    game_scope: Option<GameScope>,
    /// The fingers that went down on the gear or the modal: the settings own them until they lift.
    modal_fingers: HashSet<u64>,
    /// The fingers that went down on the quick bar island: it owns them until they lift, so the
    /// game sees neither their moves nor their lifts.
    quick_fingers: HashSet<u64>,
    /// The overlay changed and the screen has to be drawn again, whether or not a tick ran.
    overlay_dirty: bool,
    /// Where the pointer (a mouse, or the last finger) last was, in window pixels: the wheel
    /// scrolls what is under it.
    pointer_at: (f64, f64),
    /// Whether the system asks for the light theme, `None` when the window cannot say.
    system_light: Option<bool>,
    /// The soft keyboard was raised for the library's search field or a field of an editor.
    launcher_ime: bool,
    /// The open input box was tapped: the soft keyboard is asked for again.
    entry_keyboard_asked: bool,
    /// The fingers that went down on the open diagnostic panel: it owns them until they lift.
    panel_fingers: HashMap<u64, PanelFinger>,
    /// When the app began: the monotonic clock the host's frame-rate window is measured on
    /// ([`EngineHost::record_ticks`]).
    epoch: Instant,
    /// The frames the game ran and presented lately: the pacing line of the developer HUD
    /// (the present interval's p95, the late ticks and the wake-ups that caught up).
    pacing: PacingStats,
    /// The figures of the performance display, held between their measurements.
    figures: figures::Figures,
    /// The scheduler's performance hint session for this thread (Android 13 and later): every
    /// game frame reports its work against the 60 Hz frame.
    adpf: crate::adpf::Adpf,
    /// Where in the display's refresh cycle the game's ticks run.
    tick_phase: crate::vsync_clock::TickPhase,
    /// The device's UI face the overlay and the library screen draw their text with.
    ui_font: Option<Arc<wolf_render::FontFace>>,
    /// Where each finger on the screen last was: a touch that jumps to the corner of the unit
    /// square from elsewhere is the left stick of a controller ([`stick_event`]).
    touch_positions: HashMap<u64, (f64, f64)>,
    /// The left stick as steps of the library's focus and of the settings drawer's rows.
    stick_steps: StickSteps,
    /// The D-pad or arrow key held on the library or the settings drawer, whose repeats the OS
    /// does not send.
    dpad_steps: StickSteps,
    /// What the running game reads, found while it plays; `None` when it is not scanned
    /// ([`ControlsScan`]).
    controls_scan: Option<ControlsScan>,
    /// What each game scanned in this run was found to read, by slug.
    controls_found: HashMap<String, wolf_core::KeyRequirements>,
    /// The live touch layout editor, while it is open over the paused game.
    editor: Option<EditorRun>,
    /// The fingers a button of the player's layout took to open the settings: the game never
    /// sees them, down to their lift.
    spent_fingers: HashSet<u64>,
    /// The map and the number of returns to the title the toggles were last cleared for: a new
    /// map or a reset lets go of every latched button.
    latch_marker: (u32, u32),
}

/// Whether a tap or a drag on a script screen is read by probing a copy of the game: a tap
/// selects the item under the finger and a second tap confirms, a drag moves the selection with the
/// finger ([`EngineHost::probe_taps`]), an `EasyWolf` host option. On here, as the player's "Menu
/// Tap Probing" setting is by default; the settings session lays the saved choice over it.
const PROBE_TAPS: bool = true;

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
        let session = touch_session();
        let epoch = Instant::now();
        let mut app = Self {
            host,
            tracker: TouchTracker::new(0, 0),
            pointer: PointerInput::new(),
            screen: (0, 0),
            hardware_keys: HardwareKeys::default(),
            frozen_frame_for: None,
            has_stepped: false,
            last_render: None,
            fps,
            timestep: FixedTimestep::new(fps, epoch),
            presenter: None,
            audio: Box::new(NoAudioHandle),
            mode: Mode::Game,
            library: None,
            picker: None,
            awaiting_pick: None,
            update_check: wolf_host::update_check::UpdateCheck::default(),
            import: None,
            pending_archive_cleanup: None,
            import_request: None,
            pending_duplicate: None,
            pending_extract_preserve_new: None,
            import_replacing: false,
            notification_import_slug: None,
            pending_clear_import_on_launcher: false,
            pending_clear_remove_on_launcher: false,
            active_remove_slug: None,
            window_focused: false,
            start_job: None,
            running_game: None,
            shortcut_wanted: None,
            switch_to: None,
            orientation_shown: None,
            remove_job: None,
            import_notice: NoticeThrottle::default(),
            remove_notice: NoticeThrottle::default(),
            wake_lock_held: false,
            patch_job: None,
            awaiting_create: None,
            saves_plan: None,
            saves_pending: None,
            saves_import: None,
            own_saves_asked: None,
            own_saves_start: None,
            saves_export: None,
            settings: None,
            soundfont_job: None,
            shared_state: SharedFolderState::Hidden,
            check: None,
            checked: None,
            just_listed: false,
            game_fingers: HashSet::new(),
            map_stick: None,
            long_press_ticks: 0,
            exit_requested: false,
            system_ui: None,
            follow_locale: None,
            activity_ending: None,
            safe_top: None,
            keep_screen_on: None,
            keep_screen_on_applied: None,
            haptics: None,
            ui_haptics: None,
            ui_audio: UiAudio::silent(),
            speech: None,
            session,
            game_scope: None,
            modal_fingers: HashSet::new(),
            quick_fingers: HashSet::new(),
            overlay_dirty: false,
            pointer_at: (0.0, 0.0),
            system_light: None,
            launcher_ime: false,
            entry_keyboard_asked: false,
            panel_fingers: HashMap::new(),
            epoch,
            pacing: PacingStats::new(PACING_FRAMES),
            figures: figures::Figures::default(),
            adpf: crate::adpf::Adpf::open(wolf_host::perf_hint::frame_target(GAME_FRAME_RATE)),
            tick_phase: crate::vsync_clock::TickPhase::default(),
            ui_font: None,
            touch_positions: HashMap::new(),
            stick_steps: StickSteps::default(),
            dpad_steps: StickSteps::default(),
            controls_scan: None,
            controls_found: HashMap::new(),
            editor: None,
            spent_fingers: HashSet::new(),
            latch_marker: (0, 0),
        };
        app.install_settings();
        app
    }

    /// Draws the app's own text (the settings modal, the HUD, the library screen) with `font`, a
    /// face of the device ([`wolf_host::FontLibrary::system_ui_font`]); `None`, or a character the
    /// face lacks, is the built-in 8x8 font.
    pub fn set_ui_font(&mut self, font: Option<Arc<wolf_render::FontFace>>) {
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

    /// Sets what reads the device's language again, run when the configuration changes.
    pub fn set_locale(&mut self, follow: impl Fn() + 'static) {
        self.follow_locale = Some(Box::new(follow));
    }

    /// Sets what tells that the activity is being destroyed. The event loop ends itself then:
    /// winit does not end it, and Android waits in `onDestroy` until it has ended.
    pub fn set_activity_ending(&mut self, ending: impl Fn() -> bool + 'static) {
        self.activity_ending = Some(Box::new(ending));
    }

    /// True once the activity is being destroyed; the settings are written then, as on a pause.
    fn ends_with_activity(&mut self) -> bool {
        let ending = self.activity_ending.as_ref().is_some_and(|ending| ending());
        if ending {
            self.flush_settings();
        }
        ending
    }

    /// The device's configuration changed while the app runs, its language maybe: the menus
    /// are drawn again in whatever they follow now.
    pub(super) fn on_configuration_changed(&mut self) {
        if let Some(follow) = &self.follow_locale {
            let before = wolf_text::language();
            follow();
            if wolf_text::language() != before
                && let Mode::Launcher(scene) = &mut self.mode
            {
                scene.reword();
            }
            self.overlay_dirty = true;
            if let Some(presenter) = &self.presenter {
                presenter.window.request_redraw();
            }
        }
    }

    /// Sets what reads how far a display cutout reaches down from the window's top.
    pub fn set_safe_top(&mut self, read: impl Fn() -> u32 + 'static) {
        self.safe_top = Some(Box::new(read));
    }

    /// Sets what keeps the screen on: `apply(true)` while a game is playing under a pack that
    /// keeps the screen on (`[platform.android.features] keep_screen_on`, on by default),
    /// `apply(false)` otherwise (the library, a pack that lets the screen sleep).
    pub fn set_keep_screen_on(&mut self, apply: impl Fn(bool) + 'static) {
        self.keep_screen_on = Some(Box::new(apply));
        self.keep_screen_on_applied = None;
        self.sync_keep_screen_on();
    }

    /// Sets what buzzes the vibrator, run once for the haptic ticks of a frame
    /// ([`EngineHost::take_haptics`]) while the player's haptics setting is on.
    pub fn set_haptics(&mut self, buzz: impl Fn() + 'static) {
        self.haptics = Some(Box::new(buzz));
    }

    /// Sets what feels a UI cue, run once for the strongest cue of a frame of the library or the
    /// settings modal while the player's haptics setting is on.
    pub fn set_ui_haptics(&mut self, feel: impl Fn(UiCue) + 'static) {
        self.ui_haptics = Some(Box::new(feel));
    }

    /// Sets where the UI cues are heard (`UiAudio::on_device` on a phone; the default is silent).
    pub fn set_ui_audio(&mut self, audio: UiAudio) {
        self.ui_audio = audio;
    }

    /// Sets the voice every game speaks with, behind the volume settings. It is
    /// silenced when the app goes to the background and when a game ends.
    pub fn set_speech_engine(&mut self, speech: Rc<dyn SpeechEngine>) {
        self.speech = Some(speech);
        self.install_speech();
    }

    fn buzz_for_haptics(&mut self) {
        let ticks = self.host.take_haptics();
        if crate::haptics::wants_buzz(ticks, self.session.settings().haptics)
            && let Some(buzz) = &self.haptics
        {
            buzz();
        }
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

    /// Pauses `audio` on `Suspended` and resumes it on `Resumed`.
    pub fn set_audio_control(&mut self, audio: Box<dyn AudioHandle>) {
        self.audio = audio;
    }

    /// Returns the engine host driving the running game.
    pub fn host(&self) -> &EngineHost {
        &self.host
    }

    /// Opens the settings of the running game as a drawer from the right edge; a game's fingers
    /// and keys are let go, as the game stands still while it is open.
    fn open_game_drawer(&mut self) {
        let was_open = self.session.freezes_game();
        self.session.open();
        self.settings_touched(was_open);
    }
}

impl MobileApp {
    /// What to tell the window about the soft keyboard now, if anything. The library's search
    /// field raises it while it has the focus. The touch editor's label, the box of a picker of
    /// keys and the input box of a game ask for it when tapped, which is told to the window even
    /// if the app believes it is up already.
    pub(super) fn keyboard_change(&mut self) -> Option<bool> {
        // Each is taken every turn: a tap is never left for later.
        let asked = [
            std::mem::take(&mut self.entry_keyboard_asked),
            self.take_editor_keyboard_request(),
            self.session.take_keyboard_request(),
        ]
        .contains(&true);
        let typing = (!self.session.freezes_game()
            && matches!(&self.mode, Mode::Launcher(scene) if scene.wants_text_input()))
            || self.editor_wants_text()
            || self.session.is_typing_gamepad_query();
        if !asked && typing == self.launcher_ime {
            return None;
        }
        self.launcher_ime = typing;
        Some(typing || self.host.text_entry.is_some())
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
        let redrawn = matches!(event, WindowEvent::RedrawRequested);
        match event {
            WindowEvent::CloseRequested => {
                self.flush_settings();
                self.ui_audio.close();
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
            // What winit sends for every change of the device's configuration on Android.
            WindowEvent::ScaleFactorChanged { .. } => self.on_configuration_changed(),
            WindowEvent::Resized(size) => {
                self.on_resize(size);
                if let Some(presenter) = &self.presenter {
                    presenter.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => match &mut self.mode {
                Mode::Game => self.redraw_game(),
                Mode::Launcher(scene) => {
                    if let Some(presenter) = &mut self.presenter {
                        presenter.set_frame_rate(NO_FRAME_RATE_PREFERENCE_HZ);
                        let (width, height) = self.screen;
                        // The settings modal is the only thing drawn over the library; closed, it
                        // and the layer a game left behind hold nothing.
                        self.session.release_frames();
                        let layer = self.session.freezes_game().then(|| {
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
        // The modal raises its cues when it is composed, which is when it opens and closes.
        if redrawn {
            self.feel_ui_cues(Instant::now());
        }
    }

    /// Runs the ticks that are due, requests a redraw if any ran, and sleeps
    /// until the next one. With no window the loop just waits for `Resumed`.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // First: a destroyed activity has no window left.
        if self.ends_with_activity() {
            event_loop.exit();
            return;
        }
        if self.presenter.is_none() {
            event_loop.set_control_flow(self.background_flow());
            return;
        }
        let report = self.tick(Instant::now());
        self.feel_ui_cues(Instant::now());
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
        if let Some(opened) = report.text_entry
            && let Some(presenter) = &self.presenter
        {
            presenter.window.set_ime_allowed(opened);
        }
        if let Some(shown) = self.keyboard_change()
            && let Some(presenter) = &self.presenter
        {
            presenter.window.set_ime_allowed(shown);
        }
        if let Some(presenter) = &self.presenter {
            // The modal freezes the game, so its own changes ask for the redraw.
            // A switch that is still sliding on the open modal asks for frames as well.
            let animating = self.session.is_animating();
            // Taken every turn, whatever the other reasons: a request is never left for later.
            let dirty = std::mem::take(&mut self.overlay_dirty);
            let session_open = self.session.freezes_game();
            if report.ticks > 0 || dirty || animating || (session_open && dirty) {
                presenter.window.request_redraw();
            }
        }
        let mut wake = self
            .tick_phase
            .run_at(self.timestep.next_tick(), self.locks_tick_phase());
        if self.draws_between_ticks()
            && let Some(presenter) = &self.presenter
        {
            let next = next_motion_frame(
                presenter.waits_for_vblank(),
                self.last_render,
                Instant::now(),
            );
            if next.redraw {
                presenter.window.request_redraw();
            }
            wake = next.wake.map_or(wake, |at| wake.min(at));
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
