//! The player's settings while the game runs: the values, the in-game modal that edits them, the
//! overlay drawn over the game, and what has to follow an edit.
//!
//! Every front end holds one [`SettingsSession`] and forwards its input to it, so the three of
//! them behave the same: the modal opens from a key (or the host's own button) and freezes the game while it is
//! open, the sliders reach the audio at once, the host's interaction switches follow the
//! settings, and an edit is reported once for the front end to save. The session reads no file
//! and draws on no window; the front end gives it input and takes pixels.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use wolf_core::{AudioEngine, EventScope, VariableStore};
use wolf_render::overlay::{HudBounds, HudStats, OverlayCanvas, hud_bounds, render_hud};
use wolf_render::{AudioLevels, HudTab};

use crate::quick_bar::{QuickBar, QuickBarLayout, QuickBarStamp};
use crate::settings_overlay::pages::hud_allowed;
use crate::settings_overlay::{SettingsNav, SettingsOverlay, SettingsTab};
use crate::slint_hud::{HudCopy, HudEvent, HudTool, HudTools, MAX_SPEED, SlintHud};
use crate::slint_overlay::{
    About, ModalSpot, PointerPhase, SettingsPresentation, SlintEvent, SlintOverlay, Storage,
};
use crate::slint_platform;
use wolf_host::audio_volume::{SpeechGain, VolumeHandle, Volumes, scaled, scaled_speech};
use wolf_host::engine::EngineHost;
use wolf_host::overlay_layer::OverlayLayer;
use wolf_host::pack_config::{SettingsPolicy, TargetPlatform};
use wolf_host::settings::{
    FAST_FORWARD_MAX, FAST_FORWARD_MIN, FilterMode, LONG_PRESS_MAX_MS, LONG_PRESS_MIN_MS,
    PlayerSettings, SoundFontChoice,
};
use wolf_host::speech::SpeechEngine;
use wolf_host::ui_feedback::UiCue;
use wolf_host::update_check::{REPOSITORY_URL, UpdateStatus};

/// The system variables the settings share with the engine.
const SYS_KEY_CONFIRM: u32 = 52;
const SYS_KEY_CANCEL: u32 = 53;
const SYS_KEY_SUB: u32 = 54;
const SYS_BGM_VOLUME: u32 = 100;
const SYS_BGS_VOLUME: u32 = 101;
const SYS_SE_VOLUME: u32 = 102;
const SYS_FILTER: u32 = 140;
/// The raw reference of system variable 0.
const SYSTEM_RAW_BASE: i32 = 9_000_000;

fn n_raw(n: u32) -> i32 {
    i32::try_from(n).unwrap_or(0)
}

/// The value of `SysVar[140]` a filter mode stands for: 1 for the smoothed ones, else 0.
fn filter_to_variable(mode: FilterMode) -> i32 {
    i32::from(matches!(
        mode,
        FilterMode::Linear | FilterMode::SharpBilinear
    ))
}

/// `SysVar[100..=102]`, `SysVar[52..=54]` and `SysVar[140]` as the engine holds them.
fn read_system_variables(vars: &VariableStore) -> ((i32, i32, i32), (i32, i32, i32), i32) {
    (
        (
            vars.system_var(SYS_BGM_VOLUME),
            vars.system_var(SYS_BGS_VOLUME),
            vars.system_var(SYS_SE_VOLUME),
        ),
        (
            vars.system_var(SYS_KEY_CONFIRM),
            vars.system_var(SYS_KEY_CANCEL),
            vars.system_var(SYS_KEY_SUB),
        ),
        vars.system_var(SYS_FILTER),
    )
}

/// How far the modal's animations move on each frame that is drawn while one runs.
const ANIMATION_STEP: Duration = Duration::from_millis(16);

/// The least time between two snapshots of the developer panel's live figures. Some of them change
/// every tick, and each change draws and uploads the whole window.
const HUD_REFRESH_INTERVAL: Duration = Duration::from_millis(100);

/// What of the developer panel the player chooses or sizes: a change of any of it is shown at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HudPanelView {
    window: (u32, u32),
    /// The bits of the player's interface size.
    ui_scale: u32,
    tab: HudTab,
    page: u32,
    scroll: u32,
    pan: u32,
    tools: HudTools,
}

/// The snapshot the developer panel shows: what of the panel it was made for, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HudSnapshotStamp {
    view: HudPanelView,
    at: Duration,
}

impl HudSnapshotStamp {
    /// Whether the panel, asked to show `view` at `now`, needs another snapshot than `last`.
    fn is_due(last: Option<Self>, view: HudPanelView, now: Duration) -> bool {
        last.is_none_or(|last| {
            last.view != view || now.saturating_sub(last.at) >= HUD_REFRESH_INTERVAL
        })
    }
}

/// Gives `hud` the developer panel of `host`: a new snapshot when what the player chose differs
/// from the one `last` stands for or the HUD has lost its rows, else only every
/// [`HUD_REFRESH_INTERVAL`], for the live figures.
fn show_hud_panel(
    hud: &mut SlintHud,
    last: &mut Option<HudSnapshotStamp>,
    window: (u32, u32),
    ui_scale: f32,
    host: &EngineHost,
    tools: HudTools,
) {
    hud.set_engine_fonts(Some(Rc::clone(&host.fonts)));
    // A browser has no clock of Slint's own: each frame of the panel is a step of it.
    slint_platform::advance_clock(ANIMATION_STEP);
    let view = HudPanelView {
        window,
        ui_scale: ui_scale.to_bits(),
        tab: host.hud.tab(),
        page: host.hud.page(),
        scroll: host.hud.scroll(),
        pan: host.hud.pan(),
        tools,
    };
    let now = slint_platform::now();
    if !hud.rows_are_stale() && !HudSnapshotStamp::is_due(*last, view, now) {
        return;
    }
    let narrow = SlintHud::is_narrow(window.0, window.1, ui_scale);
    let snapshot = host.hud_snapshot(narrow);
    hud.show_panel(window, ui_scale, &snapshot, view.scroll, view.pan, tools);
    *last = Some(HudSnapshotStamp { view, at: now });
}

/// What the modal edits: the settings every game starts from, or the overrides of one game.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SettingsContext {
    /// The app's own settings, which every game follows unless it overrides them.
    #[default]
    System,
    /// One game's overrides, laid over the system settings. `game_id` is the key the front end
    /// keeps the game's settings under (its slug).
    Game {
        /// The game's title, for the modal's header.
        title: String,
        /// The key the game's settings are kept under.
        game_id: String,
    },
}

/// What the modal's bottom-left button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Footer {
    /// Closes the modal (the system settings).
    Close,
    /// Ends the running game for the library (a game's settings, opened in the game).
    ReturnToLauncher,
    /// Ends the running game and the app with it (opened in the game, with no library to return to).
    QuitGame,
    /// Drops the game's overrides (a game's settings, opened from the library).
    ResetToDefaults,
}

impl SettingsContext {
    fn footer(&self, in_game: bool, has_launcher: bool) -> Footer {
        match (self, in_game) {
            (_, true) if has_launcher => Footer::ReturnToLauncher,
            (_, true) => Footer::QuitGame,
            (Self::System, false) => Footer::Close,
            (Self::Game { .. }, false) => Footer::ResetToDefaults,
        }
    }

    /// The eyebrow, title and subtitle of the modal's header.
    fn header(&self) -> (&str, &str, &str) {
        match self {
            Self::System => (
                "EASYWOLF SYSTEM",
                "System Settings",
                "Global defaults applied to all games",
            ),
            Self::Game { title, .. } => ("GAME OVERRIDE", "Game Settings", title),
        }
    }
}

impl Footer {
    fn label(self) -> &'static str {
        match self {
            Self::Close => "Close",
            Self::ReturnToLauncher => "Return to Launcher",
            Self::QuitGame => "Quit Game",
            Self::ResetToDefaults => "Reset to Defaults",
        }
    }
}

/// See the [module](self).
#[derive(Debug)]
pub struct SettingsSession {
    settings: PlayerSettings,
    /// What the game's pack lets the player see and change ([`Self::set_policy`]).
    policy: SettingsPolicy,
    overlay: SettingsOverlay,
    soundfonts: Vec<String>,
    layer: OverlayLayer,
    /// The face the overlay's text is drawn with; `None` is the built-in 8 x 8 font.
    font: Option<Arc<wolf_render::FontFace>>,
    /// Counts the calls of [`Self::set_font`], for the stamp of the Quick Actions pill's picture.
    font_generation: u64,
    volume: Option<VolumeHandle>,
    /// The front end silences the sound because its window is out of focus
    /// ([`Self::set_focus_muted`]): the master volume then counts as 0, the sliders unchanged.
    focus_muted: bool,
    /// The master volume the speech [`Self::wrap_speech`] wrapped speaks at.
    speech_gain: SpeechGain,
    /// Counts the edits, so [`Self::sync_host`] knows when to apply.
    revision: u64,
    applied: Option<u64>,
    /// An edit has not been reported by [`Self::take_save`] yet.
    unsaved: bool,
    /// The modal's "Diagnostic Panel" row closed it, and [`Self::sync_host`] has not opened the
    /// panel yet.
    diagnostic_pending: bool,
    /// The Material modal Slint draws and takes the pointer for, while the modal is open (and a
    /// drawer slides out).
    slint: Option<SlintOverlay>,
    /// The modal that was last closed, kept with its frame buffer for the next opening: making
    /// its component again is what an opening would otherwise wait for.
    slint_parked: Option<SlintOverlay>,
    /// The layer holds the Slint modal's frame.
    layer_is_slint: bool,
    /// Where the modal's card stood, in place, when the layer last took a whole frame of it;
    /// `None` while a drawer moved. A frame of a card still there changes it alone.
    card_drawn: Option<HudBounds>,
    /// What the modal edits ([`Self::set_context`]).
    context: SettingsContext,
    /// The modal is opened over a running game, not over the library. The default, as a front end
    /// without a library (the desktop, the web) only ever opens it over the game.
    in_game: bool,
    /// A library exists to return to. False for a front end that is the game alone (the desktop
    /// runs one game per process), whose in-game button then reads "Quit Game".
    has_launcher: bool,
    /// The modal's "Reset to Defaults" button was pressed and [`Self::take_reset_to_defaults`]
    /// has not told the front end yet.
    reset_to_defaults: bool,
    /// How the modal stands in the window: a dialog, or a drawer on the right edge.
    presentation: SettingsPresentation,
    /// The header shows the [B] BACK hint.
    show_key_hints: bool,
    /// Whether the system asks for the light theme, for a player whose theme is the system's.
    system_light: Option<bool>,
    /// What the About section says, when the front end set it up. Shown on the system settings
    /// only: it is about the app, not about a game.
    about: Option<About>,
    /// Where the check for a newer release stands.
    update_status: UpdateStatus,
    /// A link the modal asked for that [`Self::take_open_url`] has not handed over yet.
    open_url: Option<String>,
    /// The modal's "Check for Updates" button was pressed and [`Self::take_update_check`] has not
    /// told the front end yet.
    update_check_requested: bool,
    /// The modal's "Export Logs" button was pressed and [`Self::take_log_export`] has not told
    /// the front end yet.
    log_export_requested: bool,
    /// What the Diagnostics card says about the last export; empty for its standing hint.
    export_status: String,
    /// What the Storage card says, when the front end set it up. Shown on the system settings
    /// only.
    storage: Option<Storage>,
    /// The Controls tab's gamepad remapping list, when the front end set it up. Shown on a game's
    /// settings only.
    gamepad: Option<gamepad::GamepadRemap>,
    /// The Controls tab's "Customize Touch Layout" button: offered, and pressed.
    touch_editor: touch_editor::TouchEditorEntry,
    /// The Storage card asked for something that [`Self::take_storage_request`] has not handed
    /// over yet.
    storage_request: Option<StorageRequest>,
    /// The Developer HUD Slint draws: the performance pill, and the diagnostic panel over the
    /// game. Made when first needed.
    hud: Option<SlintHud>,
    /// Where the HUD's frame is on the layer; `None` when the layer holds something else.
    hud_drawn: Option<HudBounds>,
    /// The snapshot the developer panel shows; `None` when the next frame needs a new one.
    hud_snapshot: Option<HudSnapshotStamp>,
    /// The Fast-Forward the panel's stepper set, 1 for none. Not saved: a session's own.
    hud_speed: u32,
    /// What a copy button of the panel asked for that [`Self::take_hud_copy`] has not handed over.
    hud_clip: Option<HudClip>,
    /// The selected row has its ring: a keyboard or a pad drove the modal last, not a finger.
    focus_visible: bool,
    /// `SysVar[100..=102]` (BGM, BGS, SE volume) as last synced with the engine.
    synced_sys_audio: Option<(i32, i32, i32)>,
    /// `SysVar[52..=54]` (Confirm, Cancel, Sub key) as last synced with the engine.
    synced_sys_keys: Option<(i32, i32, i32)>,
    /// `SysVar[140]` (screen filter) as last synced with the engine.
    synced_sys_filter: Option<i32>,
    /// The Quick Actions edge pill.
    quick_bar: QuickBar,
    /// The front end shows the pill now ([`Self::set_quick_bar_visible`]); off until it says so.
    quick_bar_visible: bool,
    /// What of the pill the layer holds: its stamp, and whether it is alone on the layer (`false`
    /// when it shares the layer with the HUD). `None` when the layer does not hold it.
    quick_bar_drawn: Option<(QuickBarStamp, bool)>,
}

/// What a copy button of the Developer HUD's panel wants on the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudClip {
    /// The button that was pressed.
    pub copy: HudCopy,
    /// The text to copy, the player's folder already hidden.
    pub text: String,
}

/// What the Storage card of the System tab asks of the front end, which owns the games' folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageRequest {
    /// "Change Games Folder": open the folder picker.
    Change,
    /// "Use Default Games Folder": keep the games in the app's own folder again.
    UseDefault,
}

impl SettingsSession {
    /// Creates a session over `settings`, with the modal closed, for an unpackaged game: every
    /// setting and action shows.
    pub fn new(settings: PlayerSettings) -> Self {
        Self::with_policy(
            settings,
            SettingsPolicy::unpackaged(TargetPlatform::Desktop),
        )
    }

    /// Creates a session over `settings`, with the modal closed, that shows and allows what
    /// `policy` lets the player see and change. Its locks are written over `settings` at once.
    pub fn with_policy(mut settings: PlayerSettings, policy: SettingsPolicy) -> Self {
        policy.apply_locks(&mut settings);
        let speech_gain = SpeechGain::new(Volumes::from_settings(&settings));
        Self {
            speech_gain,
            settings,
            overlay: SettingsOverlay::with_policy(policy.clone()),
            soundfonts: Vec::new(),
            layer: OverlayLayer::new(),
            font: None,
            font_generation: 0,
            volume: None,
            focus_muted: false,
            revision: 0,
            applied: None,
            unsaved: false,
            diagnostic_pending: false,
            slint: None,
            slint_parked: None,
            layer_is_slint: false,
            card_drawn: None,
            context: SettingsContext::System,
            in_game: true,
            has_launcher: true,
            reset_to_defaults: false,
            presentation: SettingsPresentation::CenteredModal,
            show_key_hints: false,
            system_light: None,
            about: None,
            update_status: UpdateStatus::Unknown,
            open_url: None,
            update_check_requested: false,
            log_export_requested: false,
            export_status: String::new(),
            storage: None,
            gamepad: None,
            touch_editor: touch_editor::TouchEditorEntry::default(),
            storage_request: None,
            hud: None,
            hud_drawn: None,
            hud_snapshot: None,
            hud_speed: 1,
            hud_clip: None,
            focus_visible: false,
            synced_sys_audio: None,
            synced_sys_keys: None,
            synced_sys_filter: None,
            quick_bar: QuickBar::with_policy(&policy),
            quick_bar_visible: false,
            quick_bar_drawn: None,
            policy,
        }
    }

    /// What the game's pack lets the player see and change.
    pub fn policy(&self) -> &SettingsPolicy {
        &self.policy
    }

    /// Takes `policy` as what the game's pack lets the player see and change: the modal (open or
    /// not), the Quick Actions pill and the Developer HUD follow it, and its locks are written over
    /// the settings, which are applied but not reported for saving. An open modal closes when the
    /// policy has no Settings.
    pub fn set_policy(&mut self, policy: SettingsPolicy) {
        if policy == self.policy {
            return;
        }
        self.overlay.set_policy(policy.clone());
        self.quick_bar.set_policy(&policy);
        for slint in [&mut self.slint, &mut self.slint_parked]
            .into_iter()
            .flatten()
        {
            slint.set_policy(policy.clone());
        }
        self.policy = policy;
        let before = self.settings.clone();
        self.policy.apply_locks(&mut self.settings);
        if self.settings != before {
            self.revision += 1;
        }
        self.quick_bar_drawn = None;
        self.push_context();
        self.show_settings();
    }

    /// Whether the policy lets the player open the Diagnostic Panel and change the HUD's mode:
    /// the Developer HUD exists and its mode is not locked. A front end asks it before it opens
    /// the panel or cycles the HUD from a key of its own.
    pub fn hud_allowed(&self) -> bool {
        hud_allowed(&self.policy)
    }

    /// Writes the policy's locks over the settings.
    fn enforce_locks(&mut self) {
        self.policy.apply_locks(&mut self.settings);
    }

    /// Shows the settings as they stand on the open Slint modal, if any.
    fn show_settings(&mut self) {
        let focused_row = self.focused_row();
        if let (Some(slint), Some(tab)) = (&mut self.slint, self.overlay.active_tab()) {
            slint.show(&self.settings, tab, focused_row);
        }
    }

    /// Sets up the Storage card of the system settings (`None`, the default, takes it away): where
    /// the games are kept and whether the player chose it. Only a front end that can move the games
    /// offers it.
    pub fn set_storage(&mut self, storage: Option<Storage>) {
        self.storage = storage;
        self.push_storage();
    }

    /// What the Storage card asked for, once. The front end then picks a folder or goes back to the
    /// default one, and calls [`Self::set_storage`] again with the outcome.
    pub fn take_storage_request(&mut self) -> Option<StorageRequest> {
        self.storage_request.take()
    }

    /// Hands the open modal the Storage card, on the system settings only.
    fn push_storage(&mut self) {
        let storage = self
            .storage
            .as_ref()
            .filter(|_| matches!(self.context, SettingsContext::System));
        if let Some(slint) = &mut self.slint {
            slint.set_storage(storage);
        }
    }

    /// Sets up the About section of the system settings (`None`, the default, takes it away): the
    /// version it names and the buttons the front end can serve.
    pub fn set_about(&mut self, about: Option<About>) {
        self.about = about;
        self.push_about();
    }

    /// Where the check for a newer release stands, shown in the About section. The front end that
    /// made the check calls this with its outcome ([`wolf_host::update_check::status_for`]).
    pub fn set_update_status(&mut self, status: UpdateStatus) {
        self.update_status = status;
        if let Some(slint) = &mut self.slint {
            slint.set_update_status(&self.update_status);
        }
    }

    /// Returns what the update check last found.
    pub fn update_status(&self) -> &UpdateStatus {
        &self.update_status
    }

    /// The link the player asked to open (the repository, a release), once. The front end opens it
    /// in the system's browser.
    pub fn take_open_url(&mut self) -> Option<String> {
        self.open_url.take()
    }

    /// True once per press of "Check for Updates": the front end then looks for a newer release
    /// and reports with [`Self::set_update_status`]. The modal already shows the check under way.
    pub fn take_update_check(&mut self) -> bool {
        std::mem::take(&mut self.update_check_requested)
    }

    /// True once per press of "Export Logs": the front end then saves or shares the log and
    /// reports with [`Self::set_export_status`].
    pub fn take_log_export(&mut self) -> bool {
        std::mem::take(&mut self.log_export_requested)
    }

    /// What the Diagnostics card says about the last export; empty for its standing hint.
    pub fn export_status(&self) -> &str {
        &self.export_status
    }

    /// Tells the modal how the last export went, in words ("Saved to ...", "Could not save ..."),
    /// or clears the line with an empty text.
    pub fn set_export_status(&mut self, status: impl Into<String>) {
        self.export_status = status.into();
        if let Some(slint) = &mut self.slint {
            slint.set_export_status(&self.export_status);
        }
    }

    /// Hands the open modal the About section, on the system settings only. Its update check is
    /// offered only where the policy allows one.
    fn push_about(&mut self) {
        let about = self
            .about
            .as_ref()
            .filter(|_| matches!(self.context, SettingsContext::System))
            .map(|about| About {
                updates: about.updates && self.policy.show_update_check(),
                ..about.clone()
            });
        if let Some(slint) = &mut self.slint {
            slint.set_about(about.as_ref());
            slint.set_update_status(&self.update_status);
        }
    }

    /// Says what the modal edits and where it is opened (`in_game`: over a running game, else over
    /// the library): the header names the context and the bottom-left button does what fits it.
    /// The settings the session holds are the front end's to switch ([`Self::adopt`]) to the
    /// ones of that context.
    pub fn set_context(&mut self, context: SettingsContext, in_game: bool) {
        self.context = context;
        self.in_game = in_game;
        self.push_context();
    }

    /// Says whether a library exists to return to. Without one the in-game button reads "Quit
    /// Game"; it is taken through [`Self::take_return_to_launcher`] like the other, and the front
    /// end ends the app on it.
    pub fn set_has_launcher(&mut self, has_launcher: bool) {
        self.has_launcher = has_launcher;
        self.push_context();
    }

    /// Returns the context the modal is opened for.
    pub fn context(&self) -> &SettingsContext {
        &self.context
    }

    /// The modal's bottom-left button, `None` where the policy hides it ("Return to Launcher"
    /// without [`SettingsPolicy::show_return_to_library`]).
    fn footer(&self) -> Option<Footer> {
        let footer = self.context.footer(self.in_game, self.has_launcher);
        let hidden = footer == Footer::ReturnToLauncher && !self.policy.show_return_to_library();
        (!hidden).then_some(footer)
    }

    /// Hands the open modal the header and the button label of the context.
    fn push_context(&mut self) {
        let footer = self.footer();
        if let Some(slint) = &mut self.slint {
            let (eyebrow, title, subtitle) = self.context.header();
            let label = footer.unwrap_or(Footer::ReturnToLauncher).label();
            slint.set_context(eyebrow, title, subtitle, label, footer.is_some());
        }
        self.push_about();
        self.push_storage();
        self.push_gamepad();
        self.push_touch_editor();
    }

    /// True once per press of the modal's "Reset to Defaults" button: the front end then drops
    /// the game's overrides and hands the system settings back ([`Self::apply_defaults`]).
    pub fn take_reset_to_defaults(&mut self) -> bool {
        std::mem::take(&mut self.reset_to_defaults)
    }

    /// Takes `settings` as the ones the open modal shows, for a change made behind its back (the
    /// overrides were dropped): the modal shows them at once, and nothing is reported for saving.
    /// The policy's locks are written over them.
    pub fn apply_defaults(&mut self, settings: PlayerSettings) {
        self.settings = settings;
        self.enforce_locks();
        self.revision += 1;
        self.unsaved = false;
        self.show_settings();
    }

    /// The row to ring on the modal: the one the overlay has selected, while a keyboard or a pad is
    /// what drives the modal.
    fn focused_row(&self) -> Option<usize> {
        self.overlay.selected_row().filter(|_| self.focus_visible)
    }

    /// Draws the overlay's text (the modal, the HUD, the developer panel's chrome) with
    /// `font`, a face of the device; `None` returns to the built-in 8 x 8 font. The next
    /// [`Self::compose`] redraws the whole overlay in it.
    pub fn set_font(&mut self, font: Option<Arc<wolf_render::FontFace>>) {
        if let Some(hud) = &mut self.hud {
            hud.set_font(font.clone());
        }
        self.font = font;
        self.font_generation = self.font_generation.wrapping_add(1);
        self.layer = OverlayLayer::new();
        self.layer_is_slint = false;
    }

    /// The face the overlay's text is drawn with.
    pub fn font(&self) -> Option<&Arc<wolf_render::FontFace>> {
        self.font.as_ref()
    }

    /// Returns the player's settings as they stand.
    pub fn settings(&self) -> &PlayerSettings {
        &self.settings
    }

    /// Takes `settings` as the player's, for a change the modal did not make (the SoundFont
    /// that finished copying). Reported for saving like any edit. The policy's locks are written
    /// over them.
    pub fn replace_settings(&mut self, mut settings: PlayerSettings) {
        self.policy.apply_locks(&mut settings);
        if self.settings != settings {
            self.settings = settings;
            self.edited();
        }
    }

    /// Takes `settings` as the player's when they changed somewhere that has already kept them
    /// (a setting screen outside the game, a job that wrote the file): applied like an edit,
    /// but not reported for saving. The policy's locks are written over them.
    pub fn adopt(&mut self, mut settings: PlayerSettings) {
        self.policy.apply_locks(&mut settings);
        if self.settings != settings {
            self.settings = settings;
            self.revision += 1;
        }
    }

    /// Forgets what was applied to the host, so the next [`Self::sync_host`] applies everything
    /// again: for a new host, or a new audio output.
    pub fn rebind(&mut self) {
        self.applied = None;
        self.hud_snapshot = None;
        self.synced_sys_audio = None;
        self.synced_sys_keys = None;
        self.synced_sys_filter = None;
    }

    /// The names of the `SoundFont` files the modal offers.
    pub fn set_soundfonts(&mut self, soundfonts: Vec<String>) {
        self.soundfonts = soundfonts;
    }

    /// Lets go of the volume handle, and with it the audio engine the handle keeps alive: after
    /// the game it wrapped ended, nothing may hold the engine and its output stream open.
    pub fn clear_audio(&mut self) {
        self.volume = None;
    }

    fn edited(&mut self) {
        self.revision += 1;
        self.unsaved = true;
    }

    /// Puts the volume settings in front of `audio`; hand the result to
    /// [`EngineHost::set_audio`]. The sliders then reach the music that is playing.
    pub fn wrap_audio(&mut self, audio: Box<dyn AudioEngine>) -> Box<dyn AudioEngine> {
        let (audio, handle) = scaled(audio, Volumes::from_settings(&self.settings));
        self.volume = Some(handle);
        audio
    }

    /// Puts the master volume setting in front of `speech`; hand the result to
    /// [`EngineHost::set_speech_engine`]. Each utterance without `/ABS` then has the slider as
    /// it stands. The SE slider reaches it through system variable 102 ([`Self::sync_host`]).
    pub fn wrap_speech(&self, speech: Box<dyn SpeechEngine>) -> Box<dyn SpeechEngine> {
        self.speech_gain.set(Volumes::from_settings(&self.settings));
        scaled_speech(speech, self.speech_gain.clone())
    }

    /// Silences (`true`) or restores (`false`) the music, the ambience and the speech at the master
    /// volume, as a pack that mutes out of focus asks. The player's sliders and settings are not
    /// touched, so the sound returns at the level it had; effects already playing finish.
    pub fn set_focus_muted(&mut self, muted: bool) {
        if self.focus_muted == muted {
            return;
        }
        self.focus_muted = muted;
        let percent = |value: u32| i32::try_from(value).unwrap_or(100);
        let audio = self.synced_sys_audio.unwrap_or((
            percent(self.settings.bgm_volume),
            percent(self.settings.bgm_volume),
            percent(self.settings.se_volume),
        ));
        self.apply_volumes(audio);
    }

    /// Whether the sound is silenced for want of focus ([`Self::set_focus_muted`]).
    pub fn is_focus_muted(&self) -> bool {
        self.focus_muted
    }

    /// Returns whether the modal shows.
    pub fn is_open(&self) -> bool {
        self.overlay.is_open()
    }

    /// Opens the modal, or closes it. A close reports the edits for saving. Nothing opens when the
    /// policy has no Settings.
    pub fn toggle(&mut self) {
        self.overlay.toggle();
    }

    /// Opens the modal unless it is open already, or the policy has no Settings.
    pub fn open(&mut self) {
        if !self.overlay.is_open() && self.policy.settings_menu_enabled() {
            self.overlay.toggle();
        }
    }

    /// Opens the modal on `tab` (or moves it there when it is open already). A tab the policy
    /// drops gives way to the first one it keeps, and nothing opens when it has no Settings.
    pub fn open_tab(&mut self, tab: SettingsTab) {
        self.overlay.open(tab);
    }

    /// Closes the modal without reporting the edits.
    pub fn close(&mut self) {
        self.overlay.close();
    }

    /// Returns the modal's state.
    pub fn overlay(&self) -> &SettingsOverlay {
        &self.overlay
    }

    /// How the modal stands in the window.
    pub fn presentation(&self) -> SettingsPresentation {
        self.presentation
    }

    /// Stands the modal as a dialog in the middle of the window (the default: the launcher, a
    /// desktop, the web) or as a drawer on the right edge (a phone in a game). It takes effect on
    /// the modal now open, if any, and on every later one.
    pub fn set_presentation(&mut self, mode: SettingsPresentation) {
        self.presentation = mode;
        if let Some(slint) = &mut self.slint {
            slint.set_presentation(mode);
        }
    }

    /// Tells the modal whether the system asks for the light theme (`None` when the window cannot
    /// say), for a player whose theme is the system's.
    pub fn set_system_light(&mut self, light: Option<bool>) {
        self.system_light = light;
        if let Some(slint) = &mut self.slint {
            slint.set_system_light(light);
        }
    }

    /// The tab the modal opens on: the one it showed last.
    pub fn last_tab(&self) -> SettingsTab {
        self.overlay.last_tab()
    }

    /// Whether the header of the modal shows the `B` BACK hint: for a front end with a keyboard
    /// or a pad behind it.
    pub fn set_show_key_hints(&mut self, show: bool) {
        self.show_key_hints = show;
        if let Some(slint) = &mut self.slint {
            slint.set_show_key_hints(show);
        }
    }

    /// Whether the game must stand still: the modal is open.
    pub fn freezes_game(&self) -> bool {
        self.is_open()
    }

    /// A keyboard or gamepad input for the modal. True when the modal took it (every input while
    /// it is open, none while it is closed).
    pub fn nav(&mut self, nav: SettingsNav) -> bool {
        let before = self.settings.clone();
        let taken = self
            .overlay
            .handle_nav(nav, &mut self.settings, &self.soundfonts);
        self.focus_visible = taken;
        let focused_row = self.focused_row();
        if let (Some(slint), Some(tab)) = (&mut self.slint, self.overlay.active_tab()) {
            slint.show(&self.settings, tab, focused_row);
        }
        self.after_input(&before);
        self.hand_over_to_diagnostic();
        taken
    }

    /// A press at window pixel `(x, y)` of a `width` x `height` window. True when the modal took
    /// it. A closed modal takes none: every touch is the game's. The open modal takes every press
    /// inside the window, since its backdrop covers it all; what the press does (a button, a
    /// switch, a tab) is decided as the pointer is lifted, in [`Self::release`].
    pub fn press(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        self.is_open() && self.slint_pointer(x, y, width, height, PointerPhase::Press)
    }

    /// The pointer or finger that pressed the modal moved to window pixel `(x, y)` of a `width` x
    /// `height` window: a slider follows it, a list scrolls. True when the open modal took it;
    /// always false while the modal is closed.
    pub fn drag(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        self.slint_pointer(x, y, width, height, PointerPhase::Move)
    }

    /// The pointer or finger that pressed the modal came up at window pixel `(x, y)`: a button,
    /// a switch or a tab is activated here. True when the open modal took it.
    pub fn release(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        self.slint_pointer(x, y, width, height, PointerPhase::Release)
    }

    /// The pointer or finger that pressed the modal was taken back by the system: nothing it held
    /// is activated.
    pub fn cancel(&mut self) {
        if self.is_open()
            && let Some(slint) = &mut self.slint
        {
            let before = self.settings.clone();
            slint.dispatch_pointer(0.0, 0.0, PointerPhase::Cancel);
            self.take_from_slint(&before, true);
        }
    }

    /// Hands a pointer to the open modal and carries what it edited into the settings.
    fn slint_pointer(
        &mut self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        phase: PointerPhase,
    ) -> bool {
        if !self.is_open() {
            return false;
        }
        let inside = |v: i32, limit: u32| v >= 0 && i64::from(v) < i64::from(limit);
        if !inside(x, width) || !inside(y, height) {
            return false;
        }
        self.sync_slint();
        let before = self.settings.clone();
        let Some(slint) = &mut self.slint else {
            return false;
        };
        // A finger took over from the pad: its ring goes.
        if phase == PointerPhase::Press {
            self.focus_visible = false;
            slint.set_focused_row(None);
        }
        slint.resize(width, height);
        // Pixel coordinates are far below what an `f32` holds exactly.
        #[allow(clippy::cast_precision_loss)]
        slint.dispatch_pointer(x as f32, y as f32, phase);
        self.take_from_slint(&before, phase != PointerPhase::Move);
        true
    }

    /// Brings the Slint modal in step with the overlay: shown when the modal has opened, put
    /// aside for the next opening when it has closed.
    fn sync_slint(&mut self) {
        let tab = self.overlay.active_tab();
        if let Some(slint) = &mut self.slint {
            // A drawer that has been closed slides out before it is put aside; one opened again
            // while it goes out starts over.
            let retire = match tab {
                Some(_) => slint.is_closing(),
                None if slint.is_closing() => slint.has_closed(),
                None => !slint.begin_close(),
            };
            if retire {
                self.slint_parked = self.slint.take();
                // The next opening draws the backdrop anew.
                self.layer_is_slint = false;
                self.card_drawn = None;
            }
        }
        if let (Some(tab), None) = (tab, &self.slint) {
            let mut slint = match self.slint_parked.take() {
                Some(mut slint) => {
                    slint.set_policy(self.policy.clone());
                    slint.reset_for_reopen(&self.settings, &self.soundfonts, tab);
                    slint
                }
                None => SlintOverlay::with_policy(
                    &self.settings,
                    &self.soundfonts,
                    tab,
                    self.policy.clone(),
                ),
            };
            slint.set_system_light(self.system_light);
            slint.set_presentation(self.presentation);
            slint.set_show_key_hints(self.show_key_hints);
            slint.set_focused_row(self.focused_row());
            slint.set_export_status(&self.export_status);
            self.slint = Some(slint);
            self.push_context();
        }
    }

    /// A turn of the mouse wheel or a trackpad scroll at window pixel `(x, y)` of a `width` x
    /// `height` window, by `delta_x` and `delta_y` pixels: the page of the open modal under it
    /// scrolls. True when the open modal took it.
    pub fn scroll(
        &mut self,
        x: i32,
        y: i32,
        delta_x: f32,
        delta_y: f32,
        width: u32,
        height: u32,
    ) -> bool {
        if !self.is_open() {
            return false;
        }
        self.sync_slint();
        let Some(slint) = &mut self.slint else {
            return false;
        };
        slint.resize(width, height);
        slint.refresh();
        slint.scroll(x, y, delta_x, delta_y)
    }

    /// Takes from the Slint modal what the player edited and pressed since the last time.
    fn take_from_slint(&mut self, before: &PlayerSettings, settle: bool) {
        let footer = self.footer();
        let Some(slint) = &mut self.slint else {
            return;
        };
        let tab = slint.store(&mut self.settings, settle);
        self.overlay.follow_tab(tab);
        for event in slint.take_events() {
            match event {
                SlintEvent::Close => self.overlay.close(),
                SlintEvent::ReturnToLauncher => match footer {
                    // The policy hides the button.
                    None => {}
                    Some(Footer::Close) => self.overlay.close(),
                    Some(Footer::ReturnToLauncher | Footer::QuitGame) => {
                        self.overlay.request_return_to_launcher();
                    }
                    Some(Footer::ResetToDefaults) => self.reset_to_defaults = true,
                },
                SlintEvent::ResetTab => {
                    self.overlay.reset_current_tab(&mut self.settings);
                    slint.show(
                        &self.settings,
                        self.overlay.active_tab().unwrap_or_default(),
                        self.overlay.selected_row().filter(|_| self.focus_visible),
                    );
                }
                SlintEvent::OpenDiagnostic => self.overlay.request_diagnostic(),
                SlintEvent::OpenRepository => {
                    self.open_url = Some(REPOSITORY_URL.to_owned());
                }
                SlintEvent::OpenUrl(url) => self.open_url = Some(url),
                SlintEvent::ViewRelease => {
                    if let UpdateStatus::Available(release) = &self.update_status {
                        self.open_url = Some(release.url());
                    }
                }
                SlintEvent::ChangeGamesFolder => {
                    self.storage_request = Some(StorageRequest::Change);
                }
                SlintEvent::UseDefaultGamesFolder => {
                    self.storage_request = Some(StorageRequest::UseDefault);
                }
                SlintEvent::ExportLogs => {
                    self.log_export_requested = true;
                    self.export_status.clear();
                    slint.set_export_status("");
                }
                SlintEvent::GamepadBind(_)
                | SlintEvent::GamepadMode(_)
                | SlintEvent::GamepadClear(_)
                | SlintEvent::GamepadReset
                | SlintEvent::GamepadAddKey
                | SlintEvent::GamepadPickerPick(_)
                | SlintEvent::GamepadPickerTab(_) => {
                    if self
                        .gamepad
                        .as_mut()
                        .is_some_and(|remap| remap.event(&event))
                    {
                        let rows = gamepad::shown_rows(self.gamepad.as_ref(), &self.context);
                        slint.set_gamepad_remap(rows.as_deref());
                        let picker = gamepad::shown_picker(self.gamepad.as_ref(), &self.context);
                        slint.set_gamepad_picker(picker.as_ref());
                    }
                }
                SlintEvent::TouchEditor => {
                    if self.touch_editor.press() {
                        self.overlay.close();
                    }
                }
                SlintEvent::CheckForUpdates => {
                    // One check at a time, and none the policy does not offer.
                    if self.policy.show_update_check()
                        && self.update_status != UpdateStatus::Checking
                    {
                        self.update_status = UpdateStatus::Checking;
                        slint.set_update_status(&self.update_status);
                        self.update_check_requested = true;
                    }
                }
            }
        }
        self.after_input(before);
        self.hand_over_to_diagnostic();
    }

    /// Where `spot` is on the open modal in a `width` x `height` window, for a front end that aims
    /// a press at it; `None` while the modal is closed.
    pub fn modal_spot(&mut self, width: u32, height: u32, spot: ModalSpot) -> Option<(i32, i32)> {
        if !self.is_open() {
            return None;
        }
        self.sync_slint();
        let slint = self.slint.as_mut()?;
        slint.resize(width, height);
        // The scrolling pages are laid out when drawn.
        slint.refresh();
        Some(slint.spot(spot))
    }

    /// Whether the open modal still moves (a switch sliding, a ripple): the front end should
    /// compose again, even with no input, until it stops.
    pub fn is_animating(&self) -> bool {
        self.slint.as_ref().is_some_and(SlintOverlay::is_animating)
    }

    /// The sounds and touches the modal asked for since the last call, oldest first: the thud of
    /// its opening or closing (a closed dialog's is kept on the modal put aside), the latch of a
    /// switch, the tick of a tab, a choice or the selected row. Drain it after the frame is
    /// composed, which is when the modal opens and closes; the front end plays the strongest
    /// ([`UiCue::strongest`]) under the player's volume and `haptics` settings.
    pub fn take_ui_cues(&mut self) -> Vec<UiCue> {
        let mut cues = self
            .slint_parked
            .as_mut()
            .map(SlintOverlay::take_ui_cues)
            .unwrap_or_default();
        cues.extend(
            self.slint
                .as_mut()
                .map(SlintOverlay::take_ui_cues)
                .unwrap_or_default(),
        );
        cues
    }

    /// Closes the modal when its "Diagnostic Panel" row asked for the panel, leaving the opening
    /// to the next [`Self::sync_host`].
    fn hand_over_to_diagnostic(&mut self) {
        if self.overlay.take_open_diagnostic() && self.hud_allowed() {
            self.overlay.close();
            self.diagnostic_pending = true;
        }
    }

    /// True once per press of the modal's "Return to Launcher" button: the front end then ends the
    /// running game (the modal has closed itself).
    pub fn take_return_to_launcher(&mut self) -> bool {
        self.overlay.take_return_to_launcher()
    }

    fn after_input(&mut self, before: &PlayerSettings) {
        if self.settings != *before {
            self.edited();
        }
        self.end_gamepad_capture_if_closed();
    }

    /// True once per edit, when the settings are ready to be saved: `pointer_held` defers it
    /// until the finger or button is up, so dragging a slider writes the file once, not on every
    /// move.
    pub fn take_save(&mut self, pointer_held: bool) -> bool {
        if self.unsaved && !pointer_held {
            self.unsaved = false;
            return true;
        }
        false
    }

    /// True when an edit is waiting to be saved, whatever `take_save` would say.
    pub fn has_unsaved(&self) -> bool {
        self.unsaved
    }

    /// The developer no-clip switch as the player has set it: on only while the developer
    /// options are unlocked.
    pub fn no_clip(&self) -> bool {
        self.settings.developer_options && self.settings.no_clip
    }

    /// How many simulation ticks a frame runs: the fast-forward speed while the player has the
    /// "Fast-Forward Active" switch on, which a touch screen needs; with the developer options
    /// unlocked also while a fast-forward key is held, or the speed the panel's stepper holds;
    /// else 1.
    pub fn tick_multiplier(&self, fast_forward_held: bool) -> u32 {
        let speed = self
            .settings
            .fast_forward_speed
            .clamp(FAST_FORWARD_MIN, FAST_FORWARD_MAX);
        let latched = if self.settings.fast_forward_latch {
            speed
        } else {
            1
        };
        if !self.settings.developer_options {
            return latched;
        }
        let held = if fast_forward_held { speed } else { 1 };
        let held = held.max(latched);
        // The panel's stepper holds a speed without a key, which a touch screen needs.
        held.max(self.hud_speed.clamp(1, MAX_SPEED))
    }

    /// Applies the settings the host owns, once after each edit and once at the start: the
    /// volumes, the tap switches and the no-clip cheat. `held_no_clip` is the held debug chord
    /// that has no-clip on besides; like the saved switch, it counts only while the developer
    /// options are unlocked.
    pub fn sync_host(&mut self, host: &mut EngineHost, held_no_clip: bool) {
        self.serve_hud(host);
        if self.applied != Some(self.revision) {
            self.applied = Some(self.revision);
            self.push_system_variables(host);
            host.tap_to_walk = self.settings.tap_to_walk;
            host.tap_dash_mode = self.settings.tap_dash_mode;
            host.tap_interact = self.settings.tap_to_interact;
            host.tap_assist = self.settings.tap_assist;
            host.two_finger_cancel = self.settings.two_finger_cancel;
            host.long_press_ms = self
                .settings
                .long_press_ms
                .clamp(LONG_PRESS_MIN_MS, LONG_PRESS_MAX_MS);
            host.probe_taps = self.settings.probe_taps;
            host.margin_taps = self.settings.margin_taps;
            host.swipe_step_mm = self.settings.swipe_step_mm;
            host.show_collision = self.settings.developer_options && self.settings.show_collision;
            host.show_event_ids = self.settings.developer_options && self.settings.show_event_ids;
            host.frame_interpolation = self.settings.frame_interpolation;
            host.subpixel_scrolling = self.settings.subpixel_scrolling;
            host.camera_smoothing = self.settings.camera_smoothing;
            host.set_audio_levels(
                Some(AudioLevels {
                    master: self.settings.master_volume,
                    bgm: self.settings.bgm_volume,
                    se: self.settings.se_volume,
                }),
                Some(match &self.settings.soundfont {
                    SoundFontChoice::Builtin => "Built-in".to_owned(),
                    SoundFontChoice::File(name) => name.clone(),
                }),
            );
        }
        if self.applied == Some(self.revision) {
            self.pull_system_variables(host);
        }
        host.events.world.no_clip =
            self.no_clip() || (self.settings.developer_options && held_no_clip);
        // The report's recent trace: kept only while the developer options are unlocked.
        host.set_trace_ring_enabled(self.settings.developer_options);
        host.set_developer_recording_enabled(self.settings.developer_options);
        let hud_allowed = self.hud_allowed();
        if std::mem::take(&mut self.diagnostic_pending)
            && hud_allowed
            && host.hud.tab() != HudTab::Engine
        {
            host.hud.toggle(HudTab::Engine);
        }
        // A panel the policy has no room for (a key of the front end opened it) closes.
        if !hud_allowed && host.hud.is_open() {
            host.hud.close();
        }
    }

    /// The volume handle follows the settings' master and the engine's `SysVar[100..=102]`.
    fn apply_volumes(&self, audio: (i32, i32, i32)) {
        let factor =
            |percent: i32| f32::from(u16::try_from(percent.clamp(0, 100)).unwrap_or(0)) / 100.0;
        let mut volumes = Volumes::from_settings(&self.settings);
        volumes.bgm = factor(audio.0);
        volumes.bgs = factor(audio.1);
        volumes.se = factor(audio.2);
        if self.focus_muted {
            volumes.master = 0.0;
        }
        self.speech_gain.set(volumes);
        if let Some(handle) = &self.volume {
            handle.set(volumes);
        }
    }

    /// Writes the settings into the engine's system variables (volumes 100..=102, keys 52..=54,
    /// filter 140) and records what the engine then holds.
    fn push_system_variables(&mut self, host: &mut EngineHost) {
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        let vars = &mut host.events.world.variables;
        let bgm = i32::try_from(self.settings.bgm_volume).unwrap_or(100);
        let se = i32::try_from(self.settings.se_volume).unwrap_or(100);
        // The BGS slider follows the BGM one until the game moves it apart.
        let bgs = match self.synced_sys_audio {
            Some((previous_bgm, _, _)) if vars.system_var(SYS_BGS_VOLUME) != previous_bgm => {
                vars.system_var(SYS_BGS_VOLUME)
            }
            _ => bgm,
        };
        for (n, value) in [
            (SYS_BGM_VOLUME, bgm),
            (SYS_BGS_VOLUME, bgs),
            (SYS_SE_VOLUME, se),
        ] {
            vars.set_int(scope, SYSTEM_RAW_BASE + n_raw(n), value);
        }
        for (n, key) in [
            (SYS_KEY_CONFIRM, self.settings.key_confirm),
            (SYS_KEY_CANCEL, self.settings.key_cancel),
            (SYS_KEY_SUB, self.settings.key_sub),
        ] {
            vars.set_int(
                scope,
                SYSTEM_RAW_BASE + n_raw(n),
                i32::try_from(key).unwrap_or(0),
            );
        }
        vars.set_int(
            scope,
            SYSTEM_RAW_BASE + n_raw(SYS_FILTER),
            filter_to_variable(self.settings.filter_mode),
        );
        let (audio, keys, filter) = read_system_variables(vars);
        self.synced_sys_audio = Some(audio);
        self.synced_sys_keys = Some(keys);
        self.synced_sys_filter = Some(filter);
        self.apply_volumes(audio);
    }

    /// Carries a change the game made (its System menu, a loaded save) to the settings.
    fn pull_system_variables(&mut self, host: &EngineHost) {
        let (audio, keys, filter) = read_system_variables(&host.events.world.variables);
        if self.synced_sys_audio == Some(audio)
            && self.synced_sys_keys == Some(keys)
            && self.synced_sys_filter == Some(filter)
        {
            return;
        }
        self.settings.bgm_volume = u32::try_from(audio.0.clamp(0, 100)).unwrap_or(0);
        self.settings.se_volume = u32::try_from(audio.2.clamp(0, 100)).unwrap_or(0);
        for (code, slot) in [
            (keys.0, &mut self.settings.key_confirm),
            (keys.1, &mut self.settings.key_cancel),
            (keys.2, &mut self.settings.key_sub),
        ] {
            if let Ok(code) = u32::try_from(code)
                && (100..=355).contains(&code)
            {
                *slot = code;
            }
        }
        match filter {
            0 => self.settings.filter_mode = FilterMode::Nearest,
            1 => self.settings.filter_mode = FilterMode::Linear,
            _ => {}
        }
        self.apply_volumes(audio);
        self.synced_sys_audio = Some(audio);
        self.synced_sys_keys = Some(keys);
        self.synced_sys_filter = Some(filter);
        self.edited();
        self.applied = Some(self.revision);
    }

    /// Hands the panel's drawing to the Slint HUD and carries the press it took, if any, into the
    /// panel's state and the settings.
    fn serve_hud(&mut self, host: &mut EngineHost) {
        host.hud.set_external(true);
        let Some(press) = host.hud.take_press() else {
            return;
        };
        // Whatever the press does is shown on the next frame.
        self.hud_snapshot = None;
        let Some(hud) = &mut self.hud else {
            return;
        };
        hud.press(press.x, press.y);
        let events = hud.take_events();
        // A move to another tab or page, or the close, clears the word on the Copy chips.
        let mut clear_note = false;
        for event in events {
            match event {
                HudEvent::Tab(tab) => {
                    host.hud.select(tab);
                    clear_note = true;
                }
                HudEvent::Close => {
                    host.hud.close();
                    clear_note = true;
                }
                HudEvent::PagePrevious => host.hud.page_previous(),
                HudEvent::PageNext => host.hud.page_next(),
                HudEvent::Copy(copy) => {
                    let report = matches!(copy, HudCopy::Report | HudCopy::Bundle);
                    if let Some(text) = host.hud_copy_text(report) {
                        self.hud_clip = Some(HudClip { copy, text });
                    }
                }
                HudEvent::Tool(tool) => self.toggle_tool(tool),
                HudEvent::Speed(delta) => {
                    let speed = i64::from(self.hud_speed) + i64::from(delta);
                    self.hud_speed =
                        u32::try_from(speed.clamp(1, i64::from(MAX_SPEED))).unwrap_or(1);
                }
            }
        }
        if clear_note && let Some(hud) = &mut self.hud {
            hud.set_copy_note(HudCopy::Tab, "");
        }
    }
    /// What a copy button of the Developer HUD's panel asked for, once per press: the front end
    /// puts `text` on the clipboard (or saves it where it cannot) and tells the chip how it went
    /// with [`Self::set_hud_copy_status`].
    pub fn take_hud_copy(&mut self) -> Option<HudClip> {
        self.hud_clip.take()
    }
    /// Puts a word on the Copy chip of `copy` ("Copied", "Saved"); an empty one clears it.
    pub fn set_hud_copy_status(&mut self, copy: HudCopy, note: &str) {
        if let Some(hud) = &mut self.hud {
            hud.set_copy_note(copy, note);
        }
    }

    /// A quick tool of the panel: flips the developer setting it stands for. The tools work while
    /// Developer Mode is on, as the panel shows them only then.
    fn toggle_tool(&mut self, tool: HudTool) {
        if !self.settings.developer_options {
            return;
        }
        match tool {
            HudTool::NoClip => self.settings.no_clip = !self.settings.no_clip,
            HudTool::Collisions => self.settings.show_collision = !self.settings.show_collision,
            HudTool::EventIds => self.settings.show_event_ids = !self.settings.show_event_ids,
        }
        self.enforce_locks();
        self.edited();
    }

    /// How many characters the rows of the developer panel can be panned to the left now: the
    /// widest row past the card. 0 while the rows fit or the panel is not up.
    pub fn hud_max_pan(&self) -> u32 {
        self.hud.as_ref().map_or(0, SlintHud::max_pan)
    }

    /// The Developer HUD as the settings and the host's panel ask for it. True when the HUD is on
    /// the layer (a pill, or the panel); false when there is nothing of it to show.
    fn compose_hud(
        &mut self,
        width: u32,
        height: u32,
        stats: &HudStats,
        host: Option<&EngineHost>,
        bar: Option<&(QuickBarLayout, QuickBarStamp)>,
    ) -> bool {
        let ui_scale = self.settings.ui_scale;
        let developer = self.settings.developer_options;
        let tools = HudTools {
            no_clip: developer && self.settings.no_clip,
            collisions: developer && self.settings.show_collision,
            event_ids: developer && self.settings.show_event_ids,
            speed: self.hud_speed,
            enabled: developer,
        };
        let panel = host.filter(|host| host.hud.is_open());
        let (mode, corner) = (self.settings.hud_mode, self.settings.hud_corner);
        let font = self.font.clone();
        // The layer holds something else (the panel has just opened over the modal, or over
        // nothing): the panel's figures may be old.
        if self.hud_drawn.is_none() {
            self.hud_snapshot = None;
        }
        let hud = self.hud.get_or_insert_with(|| {
            let mut hud = SlintHud::new();
            hud.set_font(font);
            hud
        });
        if let Some(host) = panel {
            let last = &mut self.hud_snapshot;
            show_hud_panel(hud, last, (width, height), ui_scale, host, tools);
        } else {
            self.hud_snapshot = None;
            if !hud.show_pill((width, height), ui_scale, mode, corner, stats) {
                return false;
            }
        }
        hud.refresh();
        let bounds = hud.bounds();
        let bar_now = bar.map(|&(_, stamp)| (stamp, false));
        let held = self.hud_drawn == Some(bounds)
            && self.layer.size() == (width, height)
            && self.quick_bar_drawn == bar_now;
        // In place rectangle by rectangle, unless the quick bar is blended over the pill.
        let in_place = held && !hud.is_panel() && quick::misses(bar, bounds);
        if in_place && hud.has_fresh_frame() {
            let damage = hud.damage_in_window();
            self.layer
                .update_regions_within(width, height, &damage, |pixels| {
                    hud.copy_damage_to_layer(pixels, width);
                });
        } else if !in_place && (hud.has_fresh_frame() || !held) {
            let regions: Vec<HudBounds> = std::iter::once(bounds)
                .chain(bar.map(|(layout, _)| layout.bounds))
                .collect();
            let quick_bar = &mut self.quick_bar;
            let face = self.font.as_deref();
            self.layer.update_slice(width, height, &regions, |pixels| {
                hud.copy_to_layer(pixels, width);
                if let Some((layout, stamp)) = bar {
                    quick_bar.blend_onto(pixels, width, layout, *stamp, face);
                }
            });
        }
        let held = self.layer.size() == (width, height);
        self.hud_drawn = held.then_some(bounds);
        self.quick_bar_drawn = bar_now.filter(|_| held);
        self.layer_is_slint = false;
        true
    }

    /// Redraws the overlay layer for a `width` x `height` window and returns it: the modal when
    /// open, else the diagnostic HUD of the settings.
    pub fn compose(&mut self, width: u32, height: u32, stats: &HudStats) -> &OverlayLayer {
        self.compose_with_host(width, height, stats, None)
    }

    /// Draws the Slint UI's new frame into the layer, when it has one or the layer is not its
    /// own: only the card, when a card in place is all that changes.
    fn compose_slint(&mut self, width: u32, height: u32) {
        let Some(slint) = &mut self.slint else {
            return;
        };
        slint.resize(width, height);
        if slint.is_animating() {
            slint.advance(ANIMATION_STEP);
        }
        slint.refresh();
        let same_layer = self.layer_is_slint && self.layer.size() == (width, height);
        if slint.has_fresh_frame() || !same_layer {
            // A card in place (a dialog, a drawer that has slid in) changes only inside itself:
            // the dimmed backdrop around it is what the last whole frame left, so the rest of
            // the window is neither copied nor uploaded. A drawer that moves, or a card that
            // has just been laid out, is copied whole.
            let card = slint
                .card_bounds()
                .filter(|bounds| !slint.drawer_is_moving() && self.card_drawn == Some(*bounds));
            if let (Some(bounds), true) = (card, same_layer) {
                self.layer
                    .update_slice_within(width, height, bounds, |pixels| {
                        slint.copy_region_to_layer(pixels, bounds)
                    });
            } else {
                let full = HudBounds {
                    x: 0,
                    y: 0,
                    width,
                    height,
                };
                self.layer
                    .update_slice(width, height, &[full], |pixels| slint.copy_to_layer(pixels));
                self.card_drawn = slint.card_bounds().filter(|_| !slint.drawer_is_moving());
            }
        }
    }

    /// Like [`Self::compose`], with the `host` whose developer diagnostic panel is drawn when it
    /// is open and the modal is not; the panel then takes the whole window, in place of the HUD
    /// badge.
    pub fn compose_with_host(
        &mut self,
        width: u32,
        height: u32,
        stats: &HudStats,
        host: Option<&EngineHost>,
    ) -> &OverlayLayer {
        self.sync_slint();
        if self.slint.is_some() {
            self.compose_slint(width, height);
            self.layer_is_slint = self.layer.size() == (width, height);
            self.hud_drawn = None;
            self.quick_bar_drawn = None;
            return &self.layer;
        }
        self.layer_is_slint = false;
        let bar = self.quick_bar_region(width, height, host);
        // The Slint HUD, unless the console's panel is still the one asked for.
        let console_panel = host.is_some_and(|host| host.hud.is_open() && !host.hud.is_external());
        if !self.overlay.is_open()
            && !console_panel
            && self.compose_hud(width, height, stats, host, bar.as_ref())
        {
            if let (Some(host), Some(hud)) = (host, &self.hud) {
                // Tells the host how many rows the card lists, for its scrolling.
                let _ = (host, hud.narrow());
            }
            return &self.layer;
        }
        self.hud_drawn = None;
        if let Some((layout, stamp)) = bar {
            self.compose_quick_bar_alone(width, height, &layout, stamp);
            return &self.layer;
        }
        self.quick_bar_drawn = None;
        let settings = &self.settings;
        let diagnostic = host.filter(|host| host.hud.is_open());
        let mut regions: Vec<HudBounds> = Vec::new();
        if self.overlay.is_open() || diagnostic.is_some() {
            regions.push(HudBounds {
                x: 0,
                y: 0,
                width,
                height,
            });
        } else {
            regions.extend(hud_bounds(
                width,
                height,
                settings.hud_mode,
                settings.hud_corner,
                stats,
            ));
        }
        let overlay = &self.overlay;
        let soundfonts = &self.soundfonts;
        self.layer.update_with_font(
            width,
            height,
            &regions,
            self.font.as_deref(),
            |canvas: &mut OverlayCanvas<'_>| {
                if overlay.is_open() {
                    overlay.render(canvas, settings, soundfonts);
                } else if let Some(host) = diagnostic {
                    host.render_diagnostic_overlay(canvas);
                } else {
                    render_hud(canvas, settings.hud_mode, settings.hud_corner, stats);
                }
            },
        );
        &self.layer
    }

    /// The layer [`Self::compose`] last drew.
    pub fn layer(&self) -> &OverlayLayer {
        &self.layer
    }
}

mod gamepad;
mod quick;
mod touch_editor;

pub use gamepad::GamepadRemapSetup;

#[cfg(test)]
mod cue_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;
