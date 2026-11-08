// crates/wolf-host/src/settings_session.rs
//! The player's settings while the game runs: the values, the in-game modal that edits them, the
//! overlay drawn over the game, and what has to follow an edit.
//!
//! Every front end holds one [`SettingsSession`] and forwards its input to it, so the three of
//! them behave the same: the modal opens from a key (or the host's own button) and freezes the game while it is
//! open, the sliders reach the audio at once, the host's interaction switches follow the
//! settings, and an edit is reported once for the front end to save. The session reads no file
//! and draws on no window; the front end gives it input and takes pixels.

use std::sync::Arc;
use std::time::Duration;

use wolf_core::AudioEngine;
use wolf_render::overlay::{HudBounds, HudStats, OverlayCanvas, hud_bounds, render_hud};
use wolf_render::{AudioLevels, HudTab};

use crate::audio_volume::{VolumeHandle, Volumes, scaled};
use crate::engine::EngineHost;
use crate::overlay_layer::OverlayLayer;
use crate::settings::{
    FAST_FORWARD_MAX, FAST_FORWARD_MIN, LONG_PRESS_MAX_MS, LONG_PRESS_MIN_MS, PlayerSettings,
    SoundFontChoice,
};
use crate::settings_overlay::{SettingsNav, SettingsOverlay, SettingsTab};
use crate::slint_hud::{HudEvent, HudTool, HudTools, MAX_SPEED, SlintHud};
use crate::slint_overlay::{
    About, ModalSpot, PointerPhase, SettingsPresentation, SlintEvent, SlintOverlay, Storage,
};
use crate::update_check::{REPOSITORY_URL, UpdateStatus};

/// How far the modal's animations move on each frame that is drawn while one runs.
const ANIMATION_STEP: Duration = Duration::from_millis(16);

/// What the modal edits: the settings every game starts from, or the overrides of one game.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SettingsContext {
    /// The app's own settings, which every game follows unless it overrides them.
    #[default]
    System,
    /// One game's overrides, laid over the system settings. `game_id` is the key the front end
    /// keeps the game's settings under (its slug).
    Game { title: String, game_id: String },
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
    overlay: SettingsOverlay,
    soundfonts: Vec<String>,
    layer: OverlayLayer,
    /// The face the overlay's text is drawn with; `None` is the built-in 8 x 8 font.
    font: Option<Arc<fontdue::Font>>,
    volume: Option<VolumeHandle>,
    /// Counts the edits, so [`Self::sync_host`] knows when to apply.
    revision: u64,
    applied: Option<u64>,
    /// An edit has not been reported by [`Self::take_save`] yet.
    unsaved: bool,
    /// The modal's "Diagnostic Panel" row closed it, and [`Self::sync_host`] has not opened the
    /// panel yet.
    diagnostic_pending: bool,
    /// The Material modal Slint draws and takes the pointer for; it lives while the modal is open.
    slint: Option<SlintOverlay>,
    /// The layer holds the Slint modal's frame.
    layer_is_slint: bool,
    /// Where the drawer stood, in place, when the layer last took a whole frame of it; `None`
    /// while it moved. A frame of a drawer still there changes that strip alone.
    drawer_drawn: Option<HudBounds>,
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
    /// What the Storage card says, when the front end set it up. Shown on the system settings
    /// only.
    storage: Option<Storage>,
    /// The Storage card asked for something that [`Self::take_storage_request`] has not handed
    /// over yet.
    storage_request: Option<StorageRequest>,
    /// The Developer HUD Slint draws: the performance pill, and the diagnostic panel over the
    /// game. Made when first needed.
    hud: Option<SlintHud>,
    /// Where the HUD's frame is on the layer; `None` when the layer holds something else.
    hud_drawn: Option<HudBounds>,
    /// The Fast-Forward the panel's stepper set, 1 for none. Not saved: a session's own.
    hud_speed: u32,
    /// The selected row has its ring: a keyboard or a pad drove the modal last, not a finger.
    focus_visible: bool,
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
    pub fn new(settings: PlayerSettings) -> Self {
        Self {
            settings,
            overlay: SettingsOverlay::new(),
            soundfonts: Vec::new(),
            layer: OverlayLayer::new(),
            font: None,
            volume: None,
            revision: 0,
            applied: None,
            unsaved: false,
            diagnostic_pending: false,
            slint: None,
            layer_is_slint: false,
            drawer_drawn: None,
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
            storage: None,
            storage_request: None,
            hud: None,
            hud_drawn: None,
            hud_speed: 1,
            focus_visible: false,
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
    /// made the check calls this with its outcome ([`crate::update_check::status_for`]).
    pub fn set_update_status(&mut self, status: UpdateStatus) {
        self.update_status = status;
        if let Some(slint) = &mut self.slint {
            slint.set_update_status(&self.update_status);
        }
    }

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

    /// Hands the open modal the About section, on the system settings only.
    fn push_about(&mut self) {
        let about = self
            .about
            .as_ref()
            .filter(|_| matches!(self.context, SettingsContext::System));
        if let Some(slint) = &mut self.slint {
            slint.set_about(about);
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

    pub fn context(&self) -> &SettingsContext {
        &self.context
    }

    /// Hands the open modal the header and the button label of the context.
    fn push_context(&mut self) {
        if let Some(slint) = &mut self.slint {
            let (eyebrow, title, subtitle) = self.context.header();
            let footer = self.context.footer(self.in_game, self.has_launcher);
            slint.set_context(eyebrow, title, subtitle, footer.label(), true);
        }
        self.push_about();
        self.push_storage();
    }

    /// True once per press of the modal's "Reset to Defaults" button: the front end then drops
    /// the game's overrides and hands the system settings back ([`Self::apply_defaults`]).
    pub fn take_reset_to_defaults(&mut self) -> bool {
        std::mem::take(&mut self.reset_to_defaults)
    }

    /// Takes `settings` as the ones the open modal shows, for a change made behind its back (the
    /// overrides were dropped): the modal shows them at once, and nothing is reported for saving.
    pub fn apply_defaults(&mut self, settings: PlayerSettings) {
        self.settings = settings;
        self.revision += 1;
        self.unsaved = false;
        let focused_row = self.focused_row();
        if let (Some(slint), Some(tab)) = (&mut self.slint, self.overlay.active_tab()) {
            slint.show(&self.settings, tab, focused_row);
        }
    }

    /// The row to ring on the modal: the one the overlay has selected, while a keyboard or a pad is
    /// what drives the modal.
    fn focused_row(&self) -> Option<usize> {
        self.overlay.selected_row().filter(|_| self.focus_visible)
    }

    /// Draws the overlay's text (the modal, the HUD, the developer panel's chrome) with
    /// `font`, a face of the device; `None` returns to the built-in 8 x 8 font. The next
    /// [`Self::compose`] redraws the whole overlay in it.
    pub fn set_font(&mut self, font: Option<Arc<fontdue::Font>>) {
        self.font = font;
        self.layer = OverlayLayer::new();
        self.layer_is_slint = false;
    }

    /// The face the overlay's text is drawn with.
    pub fn font(&self) -> Option<&Arc<fontdue::Font>> {
        self.font.as_ref()
    }

    pub fn settings(&self) -> &PlayerSettings {
        &self.settings
    }

    /// Takes `settings` as the player's, for a change the modal did not make (the SoundFont
    /// that finished copying). Reported for saving like any edit.
    pub fn replace_settings(&mut self, settings: PlayerSettings) {
        if self.settings != settings {
            self.settings = settings;
            self.edited();
        }
    }

    /// Takes `settings` as the player's when they changed somewhere that has already kept them
    /// (a setting screen outside the game, a job that wrote the file): applied like an edit,
    /// but not reported for saving.
    pub fn adopt(&mut self, settings: PlayerSettings) {
        if self.settings != settings {
            self.settings = settings;
            self.revision += 1;
        }
    }

    /// Forgets what was applied to the host, so the next [`Self::sync_host`] applies everything
    /// again: for a new host, or a new audio output.
    pub fn rebind(&mut self) {
        self.applied = None;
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

    pub fn is_open(&self) -> bool {
        self.overlay.is_open()
    }

    /// Opens the modal, or closes it. A close reports the edits for saving.
    pub fn toggle(&mut self) {
        self.overlay.toggle();
    }

    /// Opens the modal unless it is open already.
    pub fn open(&mut self) {
        if !self.overlay.is_open() {
            self.overlay.toggle();
        }
    }

    /// Opens the modal on `tab` (or moves it there when it is open already).
    pub fn open_tab(&mut self, tab: SettingsTab) {
        self.overlay.open(tab);
    }

    pub fn close(&mut self) {
        self.overlay.close();
    }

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

    /// Whether the header of the modal shows the [B] BACK hint: for a front end with a keyboard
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

    /// Brings the Slint modal in step with the overlay: made when the modal has opened, dropped
    /// (with its frame buffer) when it has closed.
    fn sync_slint(&mut self) {
        let tab = self.overlay.active_tab();
        if let Some(slint) = &mut self.slint {
            // A drawer that has been closed slides out before it is dropped; one opened again
            // while it goes out starts over.
            let drop = match tab {
                Some(_) => slint.is_closing(),
                None if slint.is_closing() => slint.has_closed(),
                None => !slint.begin_close(),
            };
            if drop {
                self.slint = None;
            }
        }
        if let (Some(tab), None) = (tab, &self.slint) {
            let mut slint = SlintOverlay::new(&self.settings, &self.soundfonts, tab);
            slint.set_system_light(self.system_light);
            slint.set_presentation(self.presentation);
            slint.set_show_key_hints(self.show_key_hints);
            slint.set_focused_row(self.focused_row());
            self.slint = Some(slint);
            self.push_context();
            self.layer_is_slint = false;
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
        let Some(slint) = &mut self.slint else {
            return;
        };
        let tab = slint.store(&mut self.settings, settle);
        self.overlay.follow_tab(tab);
        for event in slint.take_events() {
            match event {
                SlintEvent::Close => self.overlay.close(),
                SlintEvent::ReturnToLauncher => {
                    match self.context.footer(self.in_game, self.has_launcher) {
                        Footer::Close => self.overlay.close(),
                        Footer::ReturnToLauncher | Footer::QuitGame => {
                            self.overlay.request_return_to_launcher();
                        }
                        Footer::ResetToDefaults => self.reset_to_defaults = true,
                    }
                }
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
                SlintEvent::CheckForUpdates => {
                    // One check at a time.
                    if self.update_status != UpdateStatus::Checking {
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

    /// Closes the modal when its "Diagnostic Panel" row asked for the panel, leaving the opening
    /// to the next [`Self::sync_host`].
    fn hand_over_to_diagnostic(&mut self) {
        if self.overlay.take_open_diagnostic() {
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
    /// volumes, the tap switches and the no-clip cheat. `held_no_clip` is a held debug key that
    /// has no-clip on besides.
    pub fn sync_host(&mut self, host: &mut EngineHost, held_no_clip: bool) {
        self.serve_hud(host);
        if self.applied != Some(self.revision) {
            self.applied = Some(self.revision);
            if let Some(handle) = &self.volume {
                handle.set(Volumes::from_settings(&self.settings));
            }
            host.tap_to_walk = self.settings.tap_to_walk;
            host.tap_interact = self.settings.tap_to_interact;
            host.tap_assist = self.settings.tap_assist;
            host.two_finger_cancel = self.settings.two_finger_cancel;
            host.long_press_ms = self
                .settings
                .long_press_ms
                .clamp(LONG_PRESS_MIN_MS, LONG_PRESS_MAX_MS);
            host.show_collision = self.settings.developer_options && self.settings.show_collision;
            host.show_event_ids = self.settings.developer_options && self.settings.show_event_ids;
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
        host.events.world.no_clip = self.no_clip() || held_no_clip;
        if std::mem::take(&mut self.diagnostic_pending) && host.hud.tab() != HudTab::Engine {
            host.hud.toggle(HudTab::Engine);
        }
    }

    /// Hands the panel's drawing to the Slint HUD and carries the press it took, if any, into the
    /// panel's state and the settings.
    fn serve_hud(&mut self, host: &mut EngineHost) {
        host.hud.set_external(true);
        let Some(press) = host.hud.take_press() else {
            return;
        };
        let Some(hud) = &mut self.hud else {
            return;
        };
        hud.press(press.x, press.y);
        for event in hud.take_events() {
            match event {
                HudEvent::Tab(tab) => host.hud.select(tab),
                HudEvent::Close => host.hud.close(),
                HudEvent::PagePrevious => host.hud.page_previous(),
                HudEvent::PageNext => host.hud.page_next(),
                HudEvent::Tool(tool) => self.toggle_tool(tool),
                HudEvent::Speed(delta) => {
                    let speed = i64::from(self.hud_speed) + i64::from(delta);
                    self.hud_speed =
                        u32::try_from(speed.clamp(1, i64::from(MAX_SPEED))).unwrap_or(1);
                }
            }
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
        let hud = self.hud.get_or_insert_with(SlintHud::new);
        if let Some(host) = panel {
            let narrow = SlintHud::is_narrow(width, height, ui_scale);
            let snapshot = host.hud_snapshot(narrow);
            hud.show_panel(
                (width, height),
                ui_scale,
                &snapshot,
                host.hud.scroll(),
                host.hud.pan(),
                tools,
            );
        } else if !hud.show_pill((width, height), ui_scale, mode, corner, stats) {
            return false;
        }
        hud.refresh();
        let bounds = hud.bounds();
        if hud.has_fresh_frame()
            || self.hud_drawn != Some(bounds)
            || self.layer.size() != (width, height)
        {
            self.layer.update_slice(width, height, &[bounds], |pixels| {
                hud.copy_to_layer(pixels, width);
            });
        }
        self.hud_drawn = (self.layer.size() == (width, height)).then_some(bounds);
        self.layer_is_slint = false;
        true
    }

    /// Redraws the overlay layer for a `width` x `height` window and returns it: the modal when
    /// open, else the diagnostic HUD of the settings.
    pub fn compose(&mut self, width: u32, height: u32, stats: &HudStats) -> &OverlayLayer {
        self.compose_with_host(width, height, stats, None)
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
        if let Some(slint) = &mut self.slint {
            slint.resize(width, height);
            if slint.is_animating() {
                slint.advance(ANIMATION_STEP);
            }
            slint.refresh();
            let same_layer = self.layer_is_slint && self.layer.size() == (width, height);
            if slint.has_fresh_frame() || !same_layer {
                // A drawer in place changes only inside itself: the dimmed backdrop beside it is
                // what the last whole frame left, so the rest of the window is neither copied nor
                // uploaded. A drawer that moves, or has just been laid out, is copied whole.
                let drawer = slint.drawer_bounds().filter(|bounds| {
                    !slint.drawer_is_moving() && self.drawer_drawn == Some(*bounds)
                });
                if let (Some(bounds), true) = (drawer, same_layer) {
                    self.layer
                        .update_slice_within(width, height, bounds, |pixels| {
                            slint.copy_region_to_layer(pixels, bounds);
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
                    self.drawer_drawn = slint.drawer_bounds().filter(|_| !slint.drawer_is_moving());
                }
            }
            self.layer_is_slint = self.layer.size() == (width, height);
            self.hud_drawn = None;
            return &self.layer;
        }
        self.layer_is_slint = false;
        // The Slint HUD, unless the console's panel is still the one asked for.
        let console_panel = host.is_some_and(|host| host.hud.is_open() && !host.hud.is_external());
        if !self.overlay.is_open() && !console_panel && self.compose_hud(width, height, stats, host)
        {
            if let (Some(host), Some(hud)) = (host, &self.hud) {
                // Tells the host how many rows the card lists, for its scrolling.
                let _ = (host, hud.narrow());
            }
            return &self.layer;
        }
        self.hud_drawn = None;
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::RecordingAudio;
    use wolf_render::Color;
    use wolf_render::overlay::HudCorner;

    use crate::settings::HudMode;
    use crate::settings_overlay::SettingsTab;

    fn session() -> SettingsSession {
        SettingsSession::new(PlayerSettings::default())
    }

    fn open_on_audio(session: &mut SettingsSession) {
        session.overlay.open(SettingsTab::Audio);
    }

    fn host() -> EngineHost {
        EngineHost::new(crate::AssetLoader::load_from(None))
    }

    /// A face with a glyph for every printable ASCII character.
    fn ascii_face() -> Arc<fontdue::Font> {
        use wolf_render::test_font::{TestGlyph, synthetic_font_with};
        let glyphs: Vec<TestGlyph> = (' '..='~')
            .map(|c| TestGlyph {
                c,
                advance: 600,
                bottom: 0,
            })
            .collect();
        let bytes = synthetic_font_with("Ascii", &glyphs, 800);
        Arc::new(fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).unwrap())
    }

    /// The window of a pointer test, and a layer drawn once so the Slint modal has its size.
    const WINDOW: (u32, u32) = (1280, 720);

    /// Opens the modal's frame for `session` (it is sized and laid out by its first compose).
    fn compose_once(session: &mut SettingsSession) {
        session.compose(WINDOW.0, WINDOW.1, &HudStats::default());
    }

    /// A tap on the widget `spot` of the open modal: press and release at the same place.
    fn tap(session: &mut SettingsSession, spot: ModalSpot) {
        let (x, y) = session
            .slint
            .as_ref()
            .expect("the modal is open")
            .spot(spot);
        assert!(session.press(x, y, WINDOW.0, WINDOW.1));
        assert!(session.release(x, y, WINDOW.0, WINDOW.1));
    }

    #[test]
    fn the_pill_is_slints_and_the_overlay_font_leaves_it_as_it_is() {
        let (w, h) = (960, 540);
        let stats = HudStats {
            fps: 60.0,
            ..HudStats::default()
        };
        let mut session = SettingsSession::new(PlayerSettings {
            hud_mode: HudMode::Standard,
            hud_corner: HudCorner::TopRight,
            ..PlayerSettings::default()
        });
        let pill = session.compose(w, h, &stats).pixels().to_vec();
        let drawn: Vec<usize> = (0..pill.len()).filter(|i| pill[*i].a != 0).collect();
        assert!(!drawn.is_empty(), "the pill is drawn");
        // Only the capsule in the top right corner: nothing in the left half or the lower half.
        let (columns, rows): (Vec<usize>, Vec<usize>) = drawn
            .iter()
            .map(|i| (i % w as usize, i / w as usize))
            .unzip();
        assert!(*columns.iter().min().unwrap() > w as usize / 2);
        assert!(*rows.iter().max().unwrap() < h as usize / 4);
        // A translucent fill and some opaque text.
        assert!(pill.iter().any(|p| p.a != 0 && p.a < 255));

        // The overlay's font is for the console's text; the Slint pill is the same in either.
        session.set_font(Some(ascii_face()));
        assert!(session.font().is_some());
        assert_eq!(session.compose(w, h, &stats).pixels(), pill);
        session.set_font(None);
        assert_eq!(session.compose(w, h, &stats).pixels(), pill);
    }

    #[test]
    fn the_pill_moves_with_its_corner_and_goes_when_switched_off() {
        let (w, h) = (960, 540);
        let stats = HudStats::default();
        let mut session = SettingsSession::new(PlayerSettings {
            hud_mode: HudMode::Minimal,
            hud_corner: HudCorner::TopLeft,
            ..PlayerSettings::default()
        });
        let top_left = session.compose(w, h, &stats).pixels().to_vec();
        assert!(top_left[(20 * w as usize) + 40].a != 0, "in the top left");
        session.settings.hud_corner = HudCorner::BottomRight;
        let bottom_right = session.compose(w, h, &stats).pixels().to_vec();
        assert!(
            top_left[(20 * w as usize) + 40].a != 0 && bottom_right[(20 * w as usize) + 40].a == 0,
            "the old corner is cleared"
        );
        assert!(
            bottom_right
                .iter()
                .rev()
                .take(w as usize * 40)
                .any(|p| p.a != 0)
        );
        session.settings.hud_mode = HudMode::Off;
        assert!(
            session
                .compose(w, h, &stats)
                .pixels()
                .iter()
                .all(|p| p.a == 0),
            "nothing of the pill is left"
        );
    }

    #[test]
    fn an_open_panel_is_slints_and_a_press_outside_its_card_closes_it() {
        let (w, h) = (1280, 720);
        let mut session = SettingsSession::new(PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        });
        let mut host = host();
        session.sync_host(&mut host, false);
        assert!(host.hud.is_external(), "the session draws the panel");
        host.hud.toggle(wolf_render::HudTab::Engine);
        let dimmed = session
            .compose_with_host(w, h, &HudStats::default(), Some(&host))
            .pixels()
            .to_vec();
        assert!(dimmed[0].a > 0, "the backdrop covers the game's corner");
        assert!(
            dimmed[(h as usize / 2) * w as usize + w as usize / 2].a > 200,
            "the card is nearly opaque"
        );
        // A press in the corner is the panel's; the next sync lets the Slint panel answer it.
        assert!(host.hud.handle_click(2, 2, w, h));
        assert!(host.hud.is_open(), "answered by the next tick");
        session.sync_host(&mut host, false);
        assert!(!host.hud.is_open());
        let cleared = session.compose_with_host(w, h, &HudStats::default(), Some(&host));
        assert!(cleared.pixels().iter().all(|p| p.a == 0));
    }

    #[test]
    fn the_quick_tools_flip_the_developer_settings_only_while_it_is_unlocked() {
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.toggle_tool(HudTool::NoClip);
        session.toggle_tool(HudTool::Collisions);
        assert!(!session.settings().no_clip, "locked: nothing");
        assert!(!session.settings().show_collision);
        assert!(!session.has_unsaved());

        session.settings.developer_options = true;
        let mut host = host();
        session.toggle_tool(HudTool::NoClip);
        session.toggle_tool(HudTool::Collisions);
        session.toggle_tool(HudTool::EventIds);
        assert!(session.no_clip());
        assert!(session.has_unsaved(), "an edit to save");
        session.sync_host(&mut host, false);
        assert!(host.events.world.no_clip);
        assert!(host.show_collision && host.show_event_ids);
        session.toggle_tool(HudTool::NoClip);
        session.sync_host(&mut host, false);
        assert!(!host.events.world.no_clip);
    }

    #[test]
    fn the_panels_stepper_speeds_the_game_up_without_a_key() {
        let mut session = SettingsSession::new(PlayerSettings {
            developer_options: true,
            fast_forward_speed: 3,
            ..PlayerSettings::default()
        });
        assert_eq!(session.tick_multiplier(false), 1);
        session.hud_speed = 5;
        assert_eq!(session.tick_multiplier(false), 5);
        assert_eq!(session.tick_multiplier(true), 5, "the faster of the two");
        session.hud_speed = 2;
        assert_eq!(session.tick_multiplier(true), 3);
        session.settings.developer_options = false;
        assert_eq!(session.tick_multiplier(true), 1, "locked: none");
    }

    #[test]
    fn the_launcher_button_closes_the_modal_and_is_taken_once() {
        let mut session = session();
        assert!(!session.take_return_to_launcher());
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::Return);
        assert!(!session.is_open());
        assert!(session.take_return_to_launcher());
        assert!(!session.take_return_to_launcher());
    }

    fn owned(texts: [&str; 4]) -> (String, String, String, String) {
        let [a, b, c, d] = texts.map(str::to_owned);
        (a, b, c, d)
    }

    fn mad_father() -> SettingsContext {
        SettingsContext::Game {
            title: "a v2.x Wolf game".to_owned(),
            game_id: "mad-father".to_owned(),
        }
    }

    #[test]
    fn the_system_settings_over_the_library_have_a_close_button_that_only_closes() {
        let mut session = session();
        session.set_context(SettingsContext::System, false);
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::Return);
        assert!(!session.is_open());
        assert!(!session.take_return_to_launcher());
        assert!(!session.take_reset_to_defaults());
    }

    #[test]
    fn without_a_launcher_the_in_game_button_quits_the_game() {
        for context in [SettingsContext::System, mad_father()] {
            let mut session = session();
            session.set_context(context.clone(), true);
            assert_eq!(context.footer(true, true).label(), "Return to Launcher");
            assert_eq!(context.footer(true, false).label(), "Quit Game");
            session.set_has_launcher(false);
            session.toggle();
            compose_once(&mut session);
            tap(&mut session, ModalSpot::Return);
            assert!(!session.is_open());
            // Taken as the other button is: the front end ends the app on it.
            assert!(session.take_return_to_launcher());
            assert!(!session.take_reset_to_defaults());
        }
        // Over a library the button is not the quit button, launcher or not.
        assert_eq!(
            SettingsContext::System.footer(false, false).label(),
            "Close"
        );
    }

    #[test]
    fn a_games_settings_in_the_game_return_to_the_launcher() {
        let mut session = session();
        session.set_context(mad_father(), true);
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::Return);
        assert!(!session.is_open());
        assert!(session.take_return_to_launcher());
        assert!(!session.take_reset_to_defaults());
    }

    #[test]
    fn a_games_settings_over_the_library_reset_and_stay_open_showing_the_defaults() {
        let mut session = SettingsSession::new(PlayerSettings {
            master_volume: 20,
            ..PlayerSettings::default()
        });
        session.set_context(mad_father(), false);
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::Return);
        assert!(session.is_open());
        assert!(!session.take_return_to_launcher());
        assert!(session.take_reset_to_defaults());
        assert!(!session.take_reset_to_defaults());
        // Nothing was edited: the reset is the front end's to carry out.
        assert!(!session.has_unsaved());
        session.apply_defaults(PlayerSettings::default());
        assert_eq!(session.settings().master_volume, 100);
        assert!(!session.has_unsaved());
        compose_once(&mut session);
        assert_eq!(session.settings().master_volume, 100);
    }

    #[test]
    fn the_modal_is_headed_by_its_context_from_the_first_frame() {
        let mut session = session();
        session.set_context(mad_father(), false);
        assert_eq!(session.context(), &mad_father());
        session.toggle();
        compose_once(&mut session);
        let slint = session.slint.as_ref().unwrap();
        assert_eq!(
            slint.context(),
            owned([
                "GAME OVERRIDE",
                "Game Settings",
                "a v2.x Wolf game",
                "Reset to Defaults"
            ])
        );
        // Switching while it is open changes the header at once.
        session.set_context(SettingsContext::System, false);
        let slint = session.slint.as_ref().unwrap();
        assert_eq!(
            slint.context(),
            owned([
                "EASYWOLF SYSTEM",
                "System Settings",
                "Global defaults applied to all games",
                "Close"
            ])
        );
    }

    #[test]
    fn the_modal_toggles_and_freezes_the_game() {
        let mut session = session();
        assert!(!session.is_open() && !session.freezes_game());
        session.toggle();
        assert!(session.is_open() && session.freezes_game());
        session.toggle();
        assert!(!session.freezes_game());
    }

    #[test]
    fn open_opens_once_and_never_closes() {
        let mut session = session();
        session.open();
        assert!(session.is_open());
        session.open();
        assert!(session.is_open(), "opening an open modal leaves it open");
        session.close();
        assert!(!session.is_open());
    }

    #[test]
    fn input_is_taken_only_while_open() {
        let mut session = session();
        assert!(!session.nav(SettingsNav::Down));
        assert!(!session.press(5, 5, 1280, 720));
        session.toggle();
        assert!(session.nav(SettingsNav::Down));
        compose_once(&mut session);
        assert!(session.press(5, 5, 1280, 720), "the backdrop is taken too");
        assert!(
            session.is_open(),
            "a press only closes the modal once it is lifted"
        );
        assert!(session.release(5, 5, 1280, 720));
        assert!(!session.is_open(), "a tap outside the card closes it");
    }

    #[test]
    fn a_closed_modal_has_no_gear_to_press_and_takes_every_touch_to_the_game() {
        let mut session = session();
        let (w, h) = (1280, 720);
        // The corners where the gear sat, with the HUD in either corner, and the middle.
        for corner in [HudCorner::TopRight, HudCorner::TopLeft] {
            session.settings.hud_mode = HudMode::Standard;
            session.settings.hud_corner = corner;
            for (x, y) in [
                (w - 40, 40),
                (40, 40),
                (40, h - 40),
                (w - 40, h - 40),
                (640, 360),
            ] {
                let (x, y) = (i32::try_from(x).unwrap(), i32::try_from(y).unwrap());
                assert!(!session.press(x, y, w, h), "({x}, {y}) goes to the game");
                assert!(!session.is_open());
            }
        }
        // The key still opens it, and a press then belongs to the modal.
        session.toggle();
        assert!(session.is_open());
    }

    #[test]
    fn the_modal_stands_as_a_dialog_until_it_is_made_a_drawer() {
        let mut session = session();
        assert_eq!(session.presentation(), SettingsPresentation::CenteredModal);
        session.set_presentation(SettingsPresentation::SideDrawer);
        assert_eq!(session.presentation(), SettingsPresentation::SideDrawer);
        let (w, h) = (1280, 720);
        session.toggle();
        let drawn = |session: &mut SettingsSession| {
            session
                .compose(w, h, &HudStats::default())
                .pixels()
                .to_vec()
        };
        let drawer = drawn(&mut session);
        // The top right corner of the window is the drawer's card, not the backdrop.
        let corner = drawer[w as usize - 3 + 2 * w as usize];
        assert_eq!(corner.a, 255, "the drawer reaches the corner");
        // Changing the stance while it is open takes effect on the next frame.
        session.set_presentation(SettingsPresentation::CenteredModal);
        let dialog = drawn(&mut session);
        assert!(dialog[w as usize - 3 + 2 * w as usize].a < 255);
        // And a modal opened afterwards keeps the stance chosen.
        session.set_presentation(SettingsPresentation::SideDrawer);
        session.close();
        session.toggle();
        assert_eq!(drawn(&mut session)[w as usize - 3 + 2 * w as usize].a, 255);
    }

    #[test]
    fn an_edit_is_reported_for_saving_once() {
        let mut session = session();
        assert!(!session.take_save(false));
        session.toggle();
        session.nav(SettingsNav::NextTab);
        assert!(!session.has_unsaved(), "moving between tabs edits nothing");
        open_on_audio(&mut session);
        session.nav(SettingsNav::Left);
        assert_eq!(session.settings().master_volume, 95);
        assert!(session.has_unsaved());
        assert!(!session.take_save(true), "a held pointer defers the save");
        assert!(session.take_save(false));
        assert!(!session.take_save(false), "once per edit");
        session.nav(SettingsNav::Left);
        assert!(session.take_save(false));
    }

    #[test]
    fn a_tap_on_the_modal_can_edit_the_settings() {
        let mut session = session();
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::LeftHanded);
        assert!(session.settings().left_handed);
        assert!(session.take_save(false));
        tap(&mut session, ModalSpot::LeftHanded);
        assert_eq!(session.settings(), &PlayerSettings::default());
    }

    #[test]
    fn a_drag_edits_a_slider_and_nothing_else() {
        let (w, h) = WINDOW;
        let mut session = session();
        // Closed: no drag.
        assert!(!session.drag(640, 360, w, h));

        // A tap flips the switch once; a finger that presses it and slides away to lift elsewhere
        // edits nothing more.
        session.overlay.open(SettingsTab::Controls);
        compose_once(&mut session);
        tap(&mut session, ModalSpot::LeftHanded);
        assert!(session.settings().left_handed);
        assert!(session.take_save(false));
        let (x, y) = session.modal_spot(w, h, ModalSpot::LeftHanded).unwrap();
        assert!(session.press(x, y, w, h));
        for step in (0..=400).step_by(20) {
            session.drag(x - step, y, w, h);
        }
        session.release(x - 400, y, w, h);
        assert!(session.settings().left_handed);
        assert!(!session.has_unsaved(), "sliding off a switch is no edit");

        // Over a slider it follows the pointer, and is an edit.
        assert!(session.take_save(false) || !session.has_unsaved());
        let (left, y) = session.modal_spot(w, h, ModalSpot::OpacityLeft).unwrap();
        let (right, _) = session.modal_spot(w, h, ModalSpot::OpacityRight).unwrap();
        assert!(session.press(left, y, w, h));
        // The page scrolls, and a scrolling page holds a press back for a moment (to tell a drag of
        // the page from a touch of a control) before it reaches the slider.
        std::thread::sleep(std::time::Duration::from_millis(150));
        compose_once(&mut session);
        assert!(session.drag(right + 40, y, w, h));
        assert_eq!(session.settings().pad_opacity, 1.0, "the ends hold");
        assert!(session.has_unsaved());
        assert!(!session.take_save(true), "a held pointer defers the save");
        session.release(right, y, w, h);
        assert!(session.take_save(false));
    }

    #[test]
    fn reset_tab_puts_back_only_the_shown_tab() {
        let mut session = SettingsSession::new(PlayerSettings {
            left_handed: true,
            master_volume: 40,
            ..PlayerSettings::default()
        });
        session.toggle();
        compose_once(&mut session);
        tap(&mut session, ModalSpot::Reset);
        assert!(session.is_open());
        assert!(
            !session.settings().left_handed,
            "the Controls tab was reset"
        );
        assert_eq!(
            session.settings().master_volume,
            40,
            "the Audio tab was not"
        );
        assert!(session.take_save(false));
    }

    #[test]
    fn the_close_buttons_close_the_modal() {
        for spot in [ModalSpot::CloseX, ModalSpot::Close] {
            let mut session = session();
            session.toggle();
            compose_once(&mut session);
            tap(&mut session, spot);
            assert!(!session.is_open(), "{spot:?}");
            assert!(!session.take_return_to_launcher());
        }
    }

    #[test]
    fn keyboard_edits_show_in_the_modal_and_a_slider_keeps_its_steps() {
        let mut session = session();
        open_on_audio(&mut session);
        compose_once(&mut session);
        session.nav(SettingsNav::Left);
        assert_eq!(session.settings().master_volume, 95);
        let shown = session.slint.as_ref().unwrap().shown_master_volume();
        assert!((shown - 0.95).abs() < 1e-6);
        // The modal is on the Audio tab; the System tab comes next, then the first one again.
        session.nav(SettingsNav::NextTab);
        assert_eq!(
            session.slint.as_ref().unwrap().shown_tab(),
            SettingsTab::System.index()
        );
        session.nav(SettingsNav::NextTab);
        assert_eq!(
            session.slint.as_ref().unwrap().shown_tab(),
            SettingsTab::Controls.index()
        );
    }

    #[test]
    fn replacing_the_settings_is_an_edit_only_when_they_differ() {
        let mut session = session();
        session.replace_settings(PlayerSettings::default());
        assert!(!session.has_unsaved());
        session.replace_settings(PlayerSettings {
            master_volume: 10,
            ..PlayerSettings::default()
        });
        assert!(session.has_unsaved());
        assert_eq!(session.settings().master_volume, 10);
    }

    #[test]
    fn the_volumes_follow_the_edits_through_the_wrapped_audio() {
        let recording = RecordingAudio::new();
        let mut session = SettingsSession::new(PlayerSettings {
            master_volume: 50,
            ..PlayerSettings::default()
        });
        let audio = session.wrap_audio(Box::new(recording.clone()));
        audio.play_bgm(&wolf_core::BgmTrack::from_percents(
            "BGM/a.ogg".into(),
            100,
            100,
        ));
        assert!((recording.log().bgm.unwrap().volume - 0.5).abs() < 1e-6);

        let mut host = host();
        session.sync_host(&mut host, false);
        assert!(recording.log().bgm_levels.is_empty(), "unchanged volumes");
        session.replace_settings(PlayerSettings {
            master_volume: 100,
            ..session.settings().clone()
        });
        session.sync_host(&mut host, false);
        assert_eq!(recording.log().bgm_levels, vec![2.0]);
        session.sync_host(&mut host, false);
        assert_eq!(recording.log().bgm_levels.len(), 1, "applied once per edit");
    }

    #[test]
    fn clearing_the_audio_lets_go_of_the_wrapped_engine() {
        struct Probe(std::rc::Rc<std::cell::Cell<bool>>);
        impl wolf_core::AudioEngine for Probe {
            fn play_sound(&self, _: &wolf_core::audio::SoundEffect) {}
            fn play_bgm(&self, _: &wolf_core::BgmTrack) {}
            fn stop_bgm(&self) {}
        }
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let dropped = std::rc::Rc::<std::cell::Cell<bool>>::default();
        let mut session = session();
        let audio = session.wrap_audio(Box::new(Probe(dropped.clone())));
        drop(audio);
        assert!(!dropped.get(), "the volume handle still holds the engine");
        session.clear_audio();
        assert!(dropped.get(), "the engine is gone with its handle");
        // A second clear, or a sync with no audio, is harmless.
        session.clear_audio();
        session.sync_host(&mut host(), false);
    }

    #[test]
    fn the_host_follows_the_tap_switches_and_no_clip() {
        let mut session = session();
        let mut host = host();
        session.sync_host(&mut host, false);
        assert!(host.tap_to_walk && host.tap_interact);
        assert!(!host.events.world.no_clip);

        session.replace_settings(PlayerSettings {
            tap_to_walk: false,
            tap_to_interact: false,
            tap_assist: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(!host.tap_to_walk && !host.tap_interact && host.tap_assist);

        // No-clip counts only with the developer options unlocked, and a held key adds to it.
        session.replace_settings(PlayerSettings {
            no_clip: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(!host.events.world.no_clip, "locked");
        session.sync_host(&mut host, true);
        assert!(host.events.world.no_clip, "the held key");
        session.replace_settings(PlayerSettings {
            no_clip: true,
            developer_options: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(host.events.world.no_clip, "unlocked");
        session.sync_host(&mut host, false);
        assert!(session.no_clip());
    }

    #[test]
    fn the_host_follows_the_pointer_settings_and_the_overlays_only_when_unlocked() {
        let mut session = session();
        let mut host = host();
        session.sync_host(&mut host, false);
        assert!(host.two_finger_cancel);
        assert_eq!(host.long_press_ms, 500);
        assert!(!host.show_collision && !host.show_event_ids);

        session.replace_settings(PlayerSettings {
            two_finger_cancel: false,
            long_press_ms: 900,
            show_collision: true,
            show_event_ids: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(!host.two_finger_cancel);
        assert_eq!(host.long_press_ms, 900);
        assert!(
            !host.show_collision && !host.show_event_ids,
            "the developer options are locked"
        );

        session.replace_settings(PlayerSettings {
            developer_options: true,
            show_collision: true,
            show_event_ids: false,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(host.show_collision && !host.show_event_ids);
    }

    #[test]
    fn the_fast_forward_multiplier_needs_the_developer_options_and_a_held_key() {
        for speed in 2..=8 {
            let mut session = session();
            session.replace_settings(PlayerSettings {
                developer_options: true,
                fast_forward_speed: speed,
                ..PlayerSettings::default()
            });
            assert_eq!(session.tick_multiplier(true), speed);
            assert_eq!(session.tick_multiplier(false), 1, "key up");
        }
        let mut locked = session();
        locked.replace_settings(PlayerSettings {
            fast_forward_speed: 5,
            ..PlayerSettings::default()
        });
        assert_eq!(locked.tick_multiplier(true), 1, "locked");
        // The setting's own range is the limit.
        let mut wild = session();
        wild.replace_settings(PlayerSettings {
            developer_options: true,
            fast_forward_speed: 99,
            ..PlayerSettings::default()
        });
        assert_eq!(wild.tick_multiplier(true), 10);
        wild.replace_settings(PlayerSettings {
            developer_options: true,
            fast_forward_speed: 0,
            ..PlayerSettings::default()
        });
        assert_eq!(wild.tick_multiplier(true), 2);
    }

    #[test]
    fn the_fast_forward_switch_runs_the_game_fast_without_a_key_or_developer_mode() {
        let mut session = session();
        assert_eq!(session.tick_multiplier(false), 1);
        session.replace_settings(PlayerSettings {
            fast_forward_latch: true,
            fast_forward_speed: 5,
            ..PlayerSettings::default()
        });
        assert_eq!(
            session.tick_multiplier(false),
            5,
            "no key, no developer mode"
        );
        assert_eq!(session.tick_multiplier(true), 5);
        session.replace_settings(PlayerSettings {
            fast_forward_latch: true,
            developer_options: true,
            fast_forward_speed: 4,
            ..PlayerSettings::default()
        });
        assert_eq!(session.tick_multiplier(false), 4);
        assert_eq!(session.tick_multiplier(true), 4);
        session.replace_settings(PlayerSettings {
            fast_forward_latch: true,
            fast_forward_speed: 99,
            ..PlayerSettings::default()
        });
        assert_eq!(session.tick_multiplier(false), 10, "the range is the limit");
    }

    #[test]
    fn a_drawer_in_place_redraws_only_its_own_strip() {
        let mut session = session();
        session.set_presentation(SettingsPresentation::SideDrawer);
        session.open();
        compose_once(&mut session);
        let whole = session.layer().dirty().to_vec();
        assert_eq!(whole.len(), 1);
        assert_eq!(
            whole[0].width, WINDOW.0,
            "a drawer that slides is copied whole"
        );
        std::thread::sleep(Duration::from_millis(220));
        for _ in 0..4 {
            compose_once(&mut session);
        }
        assert!(!session.slint.as_ref().unwrap().drawer_is_moving());
        let backdrop = session.layer().pixels()[0];
        assert!(backdrop.a > 0, "the game is dimmed beside the drawer");
        // Changes inside the drawer, one after another.
        for _ in 0..3 {
            tap(&mut session, ModalSpot::LeftHanded);
            compose_once(&mut session);
        }
        let strip = session.layer().dirty().to_vec();
        assert_eq!(strip.len(), 1);
        let strip = strip[0];
        assert!(strip.x > 0 && strip.width < WINDOW.0, "{strip:?}");
        assert_eq!(
            strip.x + strip.width,
            WINDOW.0,
            "the strip ends at the edge"
        );
        assert_eq!((strip.y, strip.height), (0, WINDOW.1));
        assert_eq!(
            session.layer().pixels()[0],
            backdrop,
            "the backdrop is kept"
        );
        // The drawer holds the strip: the widest it is, 480 logical pixels.
        let bounds = session.slint.as_ref().unwrap().drawer_bounds().unwrap();
        assert_eq!(i64::from(bounds.x), i64::from(strip.x));
        // A dialog is copied whole.
        let mut dialog = SettingsSession::new(PlayerSettings::default());
        dialog.open();
        compose_once(&mut dialog);
        assert_eq!(dialog.layer().dirty()[0].width, WINDOW.0);
    }

    #[test]
    fn compose_draws_the_hud_and_then_the_modal_and_never_a_gear() {
        let mut session = session();
        let (w, h) = (1280, 720);
        let stats = HudStats {
            fps: 60.0,
            ..HudStats::default()
        };
        let layer = session.compose(w, h, &stats);
        assert!(
            layer.drawn().is_empty(),
            "nothing over the game while the HUD is off"
        );
        assert!(
            layer
                .pixels()
                .iter()
                .all(|pixel| *pixel == Color::TRANSPARENT)
        );

        session.settings.hud_mode = HudMode::Minimal;
        let layer = session.compose(w, h, &stats);
        assert_eq!(layer.drawn().len(), 1, "the HUD alone");
        let inked = layer
            .pixels()
            .iter()
            .filter(|pixel| **pixel != Color::TRANSPARENT)
            .count();
        assert!(inked > 0);

        session.toggle();
        let layer = session.compose(w, h, &stats);
        assert_eq!(layer.drawn().len(), 1);
        assert_eq!(layer.drawn()[0].width, w, "the modal covers the window");

        session.toggle();
        let layer = session.compose(w, h, &stats);
        let covered = layer.pixels()[(h as usize / 2) * w as usize + w as usize / 2];
        assert_eq!(covered, Color::TRANSPARENT, "the backdrop is gone");
    }

    #[test]
    fn compose_with_a_closed_panel_matches_compose() {
        let (w, h) = (1280, 720);
        let stats = HudStats::default();
        let mut plain = session();
        let expected = plain.compose(w, h, &stats).pixels().to_vec();
        let mut with_host = session();
        let host = host();
        let layer = with_host.compose_with_host(w, h, &stats, Some(&host));
        assert_eq!(layer.pixels(), expected.as_slice());
    }

    #[test]
    fn an_open_panel_takes_the_window_in_place_of_the_hud() {
        use wolf_render::HudTab;
        let mut session = session();
        session.settings.hud_mode = HudMode::Minimal;
        let mut host = host();
        host.hud.toggle(HudTab::Engine);
        let (w, h) = (1280, 720);
        let stats = HudStats::default();
        let layer = session.compose_with_host(w, h, &stats, Some(&host));
        let [whole] = layer.drawn() else {
            panic!("one full-window region");
        };
        assert_eq!((whole.width, whole.height), (w, h));
        let corner = layer.pixels()[0];
        assert_ne!(corner, Color::TRANSPARENT, "the backdrop dims the window");

        host.hud.close();
        let layer = session.compose_with_host(w, h, &stats, Some(&host));
        assert_eq!(layer.drawn().len(), 1, "the HUD is back");
        assert_eq!(layer.pixels()[0], Color::TRANSPARENT);
    }

    #[test]
    fn the_modal_wins_over_the_panel() {
        use wolf_render::HudTab;
        let mut session = session();
        let mut host = host();
        host.hud.toggle(HudTab::Engine);
        session.toggle();
        let (w, h) = (1280, 720);
        let with_both = session
            .compose_with_host(w, h, &HudStats::default(), Some(&host))
            .pixels()
            .to_vec();
        let modal_alone = session
            .compose(w, h, &HudStats::default())
            .pixels()
            .to_vec();
        assert_eq!(with_both, modal_alone);
    }

    #[test]
    fn the_developer_row_closes_the_modal_and_opens_the_panel_on_the_engine_tab() {
        use wolf_render::HudTab;
        let mut session = SettingsSession::new(PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        });
        let mut host = host();
        session.sync_host(&mut host, false);
        session.overlay.open(SettingsTab::System);
        assert!(session.nav(SettingsNav::Up), "wraps to the last row");
        assert!(session.is_open());
        assert!(!host.hud.is_open());

        assert!(session.nav(SettingsNav::Confirm));
        assert!(!session.is_open(), "the modal is closed at once");
        assert!(!host.hud.is_open(), "the panel opens with the next sync");
        session.sync_host(&mut host, false);
        assert_eq!(host.hud.tab(), HudTab::Engine);

        // The request is spent: another sync does not toggle the panel off.
        session.sync_host(&mut host, false);
        assert_eq!(host.hud.tab(), HudTab::Engine);
    }

    #[test]
    fn a_tap_on_the_developer_button_opens_the_panel_even_over_another_tab() {
        use wolf_render::HudTab;
        let mut session = SettingsSession::new(PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        });
        let mut host = host();
        host.hud.toggle(HudTab::Audio);
        session.overlay.open(SettingsTab::System);
        // A drawer in a window tall enough that the foot of the System page, where the developer
        // rows are, shows without scrolling (a dialog is at most 680 logical pixels high).
        session.set_presentation(SettingsPresentation::SideDrawer);
        let (w, h) = (1280, 4800);
        session.compose(w, h, &HudStats::default());
        let (x, y) = session
            .modal_spot(w, h, ModalSpot::Diagnostic)
            .expect("the modal is open");
        assert!(session.press(x, y, w, h));
        assert!(session.release(x, y, w, h));
        assert!(!session.is_open());
        session.sync_host(&mut host, false);
        assert_eq!(host.hud.tab(), HudTab::Engine);
    }

    /// Opens the System tab of `session` as a drawer in a window tall enough to show all of it.
    fn open_system(session: &mut SettingsSession) -> (u32, u32) {
        session.overlay.open(SettingsTab::System);
        session.set_presentation(SettingsPresentation::SideDrawer);
        let size = (1280, 4800);
        session.compose(size.0, size.1, &HudStats::default());
        size
    }

    fn about_of_this_app() -> About {
        About {
            version: crate::update_check::APP_VERSION.to_owned(),
            links: true,
            updates: true,
        }
    }

    #[test]
    fn the_repository_button_asks_the_front_end_to_open_the_repository_once() {
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_about(Some(about_of_this_app()));
        let (w, h) = open_system(&mut session);
        assert_eq!(session.take_open_url(), None);
        let (x, y) = session.modal_spot(w, h, ModalSpot::Repository).unwrap();
        assert!(session.press(x, y, w, h));
        assert!(session.release(x, y, w, h));
        assert!(session.is_open(), "a link does not close the settings");
        assert_eq!(
            session.take_open_url().as_deref(),
            Some("https://github.com/mysterken/EasyWolf")
        );
        assert_eq!(session.take_open_url(), None, "asked once");
    }

    #[test]
    fn the_check_button_asks_for_a_check_and_shows_it_under_way() {
        use crate::update_check::UpdateStatus;
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_about(Some(about_of_this_app()));
        let (w, h) = open_system(&mut session);
        assert!(!session.take_update_check());
        let (x, y) = session.modal_spot(w, h, ModalSpot::CheckUpdates).unwrap();
        session.press(x, y, w, h);
        session.release(x, y, w, h);
        assert!(session.take_update_check());
        assert!(!session.take_update_check(), "asked once");
        assert_eq!(session.update_status(), &UpdateStatus::Checking);
    }

    #[test]
    fn the_banner_opens_the_page_of_the_release_it_names() {
        use crate::update_check::{Release, UpdateStatus};
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_about(Some(about_of_this_app()));
        session.set_update_status(UpdateStatus::Available(Release {
            tag: "v9.9.9".to_owned(),
        }));
        let (w, h) = open_system(&mut session);
        let (x, y) = session.modal_spot(w, h, ModalSpot::ViewRelease).unwrap();
        session.press(x, y, w, h);
        session.release(x, y, w, h);
        assert_eq!(
            session.take_open_url().as_deref(),
            Some("https://github.com/mysterken/EasyWolf/releases/tag/v9.9.9")
        );
    }

    #[test]
    fn a_status_set_before_the_modal_opens_is_shown_when_it_does() {
        use crate::update_check::{Release, UpdateStatus};
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_about(Some(about_of_this_app()));
        session.set_update_status(UpdateStatus::Available(Release {
            tag: "v0.2.0".to_owned(),
        }));
        open_system(&mut session);
        assert!(
            session
                .modal_spot(1280, 4800, ModalSpot::ViewRelease)
                .is_some()
        );
    }

    #[test]
    fn a_games_own_settings_have_no_about() {
        let mut session = SettingsSession::new(PlayerSettings::default());
        session.set_about(Some(about_of_this_app()));
        session.set_context(mad_father(), false);
        session.overlay.open(SettingsTab::Display);
        session.compose(1280, 4800, &HudStats::default());
        assert!(!session.slint.as_ref().unwrap().is_about_shown());
        session.set_context(SettingsContext::System, false);
        assert!(session.slint.as_ref().unwrap().is_about_shown());
    }

    #[test]
    fn the_audio_tab_gets_the_players_levels() {
        let mut session = session();
        session.settings.master_volume = 40;
        let mut host = host();
        session.sync_host(&mut host, false);
        host.hud.toggle(wolf_render::HudTab::Audio);
        // The same panel with other levels differs, so the levels reached it.
        let paint = |host: &EngineHost| {
            let mut pixels = vec![Color::TRANSPARENT; 800 * 600];
            host.render_diagnostic_overlay(&mut OverlayCanvas::from_slice(800, 600, &mut pixels));
            pixels
        };
        let first = paint(&host);
        session.settings.master_volume = 90;
        session.edited();
        session.sync_host(&mut host, false);
        assert_ne!(paint(&host), first);
    }

    #[test]
    fn adopted_settings_apply_without_asking_to_be_saved() {
        let mut session = session();
        let mut host = host();
        session.sync_host(&mut host, false);
        session.adopt(PlayerSettings {
            tap_to_walk: false,
            ..PlayerSettings::default()
        });
        assert!(!session.has_unsaved());
        session.sync_host(&mut host, false);
        assert!(!host.tap_to_walk);
        session.adopt(session.settings().clone());
        assert!(!session.take_save(false));
    }

    #[test]
    fn a_new_host_gets_everything_again_after_a_rebind() {
        let mut session = SettingsSession::new(PlayerSettings {
            tap_to_walk: false,
            ..PlayerSettings::default()
        });
        let mut first = host();
        session.sync_host(&mut first, false);
        assert!(!first.tap_to_walk);
        let mut second = host();
        session.sync_host(&mut second, false);
        assert!(second.tap_to_walk, "nothing changed, nothing applied");
        session.rebind();
        session.sync_host(&mut second, false);
        assert!(!second.tap_to_walk);
    }

    #[test]
    fn overlay_stats_come_from_the_host_measurements() {
        let mut host = host();
        let idle = host.overlay_stats(false);
        assert_eq!((idle.fps, idle.frame_time_ms), (0.0, 0.0));
        assert_eq!(idle.heap_bytes, None);
        host.record_ticks(
            std::time::Duration::ZERO,
            1,
            std::time::Duration::from_micros(40),
        );
        host.record_ticks(
            std::time::Duration::from_secs(1),
            60,
            std::time::Duration::from_micros(2400),
        );
        host.record_draw(std::time::Duration::from_micros(700));
        let stats = host.overlay_stats(false);
        assert!(stats.fps > 55.0 && stats.fps < 65.0, "{}", stats.fps);
        assert!((stats.frame_time_ms - 1000.0 / stats.fps).abs() < 1e-3);
        assert_eq!((stats.tick_time_us, stats.draw_time_us), (40, 700));
    }

    #[test]
    fn the_modal_reopens_on_the_tab_it_showed_last() {
        let mut session = session();
        assert_eq!(session.last_tab(), SettingsTab::Controls);
        session.toggle();
        assert!(session.nav(SettingsNav::NextTab));
        assert!(session.nav(SettingsNav::NextTab));
        assert_eq!(session.last_tab(), SettingsTab::Display);
        session.close();
        assert!(!session.is_open());
        session.open();
        assert_eq!(session.overlay().active_tab(), Some(SettingsTab::Display));
        session
            .modal_spot(WINDOW.0, WINDOW.1, ModalSpot::Close)
            .expect("open");
        assert_eq!(session.slint.as_ref().unwrap().shown_tab(), 2);
        // A tab picked on the modal itself is remembered too.
        session.toggle();
        session.toggle();
        assert_eq!(session.overlay().active_tab(), Some(SettingsTab::Display));
    }

    #[test]
    fn a_drawer_slides_out_before_its_modal_is_dropped() {
        let mut session = session();
        session.set_presentation(SettingsPresentation::SideDrawer);
        session.open();
        compose_once(&mut session);
        assert!(session.slint.is_some());
        assert!(session.is_animating(), "it slides in");
        session.close();
        assert!(!session.is_open(), "the game does not wait for the slide");
        compose_once(&mut session);
        assert!(session.slint.is_some(), "still on its way out");
        assert!(session.is_animating());
        std::thread::sleep(Duration::from_millis(220));
        for _ in 0..4 {
            compose_once(&mut session);
        }
        assert!(session.slint.is_none(), "gone once it has slid out");
        assert!(!session.is_animating());
        // Opened again while it goes out: a fresh drawer.
        session.open();
        compose_once(&mut session);
        session.close();
        compose_once(&mut session);
        session.open();
        compose_once(&mut session);
        assert!(
            session
                .slint
                .as_ref()
                .is_some_and(|slint| !slint.is_closing())
        );
    }

    #[test]
    fn the_wheel_scrolls_the_open_modal_and_nothing_while_it_is_closed() {
        let mut session = session();
        assert!(!session.scroll(100, 100, 0.0, -50.0, WINDOW.0, WINDOW.1));
        session.overlay.open(SettingsTab::Display);
        assert!(session.scroll(640, 360, 0.0, -50.0, WINDOW.0, WINDOW.1));
    }
}
