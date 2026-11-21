//! winit application: window, fixed 60 Hz tick loop, and presentation through
//! wgpu or, as a fallback, softbuffer.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{
    ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Icon, Window, WindowAttributes, WindowId};
use wolf_core::InputSnapshot;
use wolf_host::pacing::DisplayFacts;
use wolf_host::precise_wait::SystemWaitClock;
use wolf_host::vsync_steps::VsyncSteps;
use wolf_host::{
    EngineHost, EntryKey, HudMode, MappedPoint, OverlayLayer, PointerInput, SettingsSession,
    VsyncMode, composite_onto,
};
use wolf_render::{HudKey, PacingHud};

use crate::input_map::{
    InputMap, SystemKey, hud_key, is_fast_forward_key, is_no_clip_key, system_key,
};
use crate::options::{PacingOptions, RendererChoice};
use crate::pacing_session::{PacingSession, PresentTiming};
use crate::pointer_map::{Geometry, button_bit, view_rect};
use crate::settings_keys::{is_toggle_key, nav_key, repeats};
use crate::tick_source::{
    TickChoice, TimerTicks, choose_tick_source, describe_monitor, describe_tick_source,
};
use crate::wgpu_presenter::{self, PresenterSettings, ScaleLook, WgpuPresenter};
use wolf_host::preferences::SettingsStore;
use wolf_host::scaler::{blit_framebuffer_integer, from_surface_pixel, to_surface_pixel};
use wolf_host::winit_keys::entry_key;

type Surface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

/// Presents through softbuffer: the CPU scales each frame into the window.
struct SoftbufferPresenter {
    // Field order is drop order: the surface goes before its context and window.
    surface: Surface,
    _context: softbuffer::Context<Arc<Window>>,
    window: Arc<Window>,
    size: PhysicalSize<u32>,
}

impl SoftbufferPresenter {
    fn new(window: Arc<Window>) -> Result<Self, softbuffer::SoftBufferError> {
        let context = softbuffer::Context::new(window.clone())?;
        let surface = softbuffer::Surface::new(&context, window.clone())?;
        let mut presenter = Self {
            surface,
            _context: context,
            size: PhysicalSize::new(0, 0),
            window,
        };
        presenter.resize(presenter.window.inner_size());
        Ok(presenter)
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            match self.surface.resize(w, h) {
                Ok(()) => self.size = size,
                Err(e) => eprintln!("Failed to resize surface: {e}"),
            }
        }
    }

    /// Scales `host`'s frame into the window. Skipped while minimized. Reports
    /// whether a frame was presented, and the time to get the buffer and to
    /// scale and present into it.
    fn present(&mut self, host: &EngineHost, layer: &OverlayLayer) -> PresentTiming {
        if self.size.width == 0 || self.size.height == 0 {
            return PresentTiming::default();
        }
        let acquiring = Instant::now();
        let mut buffer = match self.surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(e) => {
                eprintln!("Failed to acquire surface buffer: {e}");
                return PresentTiming::default();
            }
        };
        let acquire = acquiring.elapsed();
        let presenting = Instant::now();
        blit_framebuffer_integer(
            host.shown_frame(),
            &mut buffer,
            self.size.width,
            self.size.height,
        );
        composite_onto(
            layer,
            &mut buffer,
            self.size.width,
            self.size.height,
            from_surface_pixel,
            to_surface_pixel,
        );
        // Lets winit request a frame callback, so RedrawRequested follows the
        // compositor's pace. Without it, Wayland stops releasing buffers and
        // softbuffer blocks in buffer_mut(), freezing the event loop.
        self.window.pre_present_notify();
        if let Err(e) = buffer.present() {
            eprintln!("Failed to present frame: {e}");
            return PresentTiming::default();
        }
        PresentTiming {
            shown: true,
            acquire,
            present: presenting.elapsed(),
        }
    }
}

/// The backend `select_renderer` settled on.
enum Chosen<G, S> {
    Wgpu(G),
    Softbuffer(S),
}

/// Applies `preference`: `Auto` tries `wgpu` and falls back to `softbuffer`
/// when it fails, `Wgpu` propagates the failure, `Software` never tries wgpu.
fn select_renderer<G, S>(
    preference: RendererChoice,
    wgpu: impl FnOnce() -> Result<G, String>,
    softbuffer: impl FnOnce() -> Result<S, String>,
) -> Result<Chosen<G, S>, String> {
    match preference {
        RendererChoice::Software => softbuffer().map(Chosen::Softbuffer),
        RendererChoice::Wgpu => wgpu().map(Chosen::Wgpu),
        RendererChoice::Auto => match wgpu() {
            Ok(presenter) => Ok(Chosen::Wgpu(presenter)),
            Err(e) => {
                eprintln!("wgpu is unavailable ({e}); falling back to softbuffer");
                softbuffer().map(Chosen::Softbuffer)
            }
        },
    }
}

/// The window and its presentation surface, created once the event loop resumes.
enum PresenterBackend {
    // Boxed: the GPU handles make it much larger than the softbuffer variant.
    Wgpu(Box<WgpuPresenter>),
    Softbuffer(SoftbufferPresenter),
}

impl PresenterBackend {
    /// Opens the backend `--renderer` (or `EASYWOLF_RENDERER`) asks for on `window`, whose frame
    /// is `frame_size`.
    fn new(
        window: Arc<Window>,
        frame_size: (u32, u32),
        renderer: RendererChoice,
        settings: PresenterSettings,
    ) -> Result<Self, String> {
        let chosen = select_renderer(
            renderer,
            || WgpuPresenter::new(window.clone(), frame_size, settings).map_err(|e| e.to_string()),
            || SoftbufferPresenter::new(window.clone()).map_err(|e| e.to_string()),
        )?;
        Ok(match chosen {
            Chosen::Wgpu(presenter) => {
                println!("Presenting with wgpu");
                Self::Wgpu(Box::new(presenter))
            }
            Chosen::Softbuffer(presenter) => {
                println!("Presenting with softbuffer (software CPU rasterizer)");
                Self::Softbuffer(presenter)
            }
        })
    }

    fn window(&self) -> &Arc<Window> {
        match self {
            Self::Wgpu(presenter) => presenter.window(),
            Self::Softbuffer(presenter) => &presenter.window,
        }
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        match self {
            Self::Wgpu(presenter) => presenter.resize(size),
            Self::Softbuffer(presenter) => presenter.resize(size),
        }
    }

    /// Shows the host's frame with the overlay `layer` over it, and reports what that took.
    fn present(&mut self, host: &EngineHost, layer: &OverlayLayer) -> PresentTiming {
        match self {
            Self::Wgpu(presenter) => presenter.present(host, layer),
            Self::Softbuffer(presenter) => presenter.present(host, layer),
        }
    }

    /// What the presenter is, for the pacing facts.
    fn describe(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::Wgpu(presenter) => presenter.describe(),
            Self::Softbuffer(_) => vec![(
                "presenter",
                "softbuffer (software CPU rasterizer)".to_owned(),
            )],
        }
    }

    /// Whether presenting waits for the display, so that frames come at its pace.
    fn waits_for_display(&self) -> bool {
        match self {
            Self::Wgpu(presenter) => wgpu_presenter::waits_for_display(presenter.present_mode()),
            Self::Softbuffer(_) => false,
        }
    }

    /// How this backend places the game in the window.
    fn geometry(&self) -> Geometry {
        match self {
            Self::Wgpu(presenter) => {
                let look = presenter.look();
                if look.stretch {
                    Geometry::Stretch
                } else if look.integer {
                    Geometry::Whole
                } else {
                    Geometry::Fractional
                }
            }
            Self::Softbuffer(_) => Geometry::Integer,
        }
    }

    /// Scales the game as `look` says from the next frame on: the player's scale and filter
    /// settings. The CPU path keeps its whole-number scale and nearest sampling.
    fn set_look(&mut self, look: ScaleLook) {
        if let Self::Wgpu(presenter) = self {
            presenter.set_look(look);
        }
    }

    /// Presents as the player's vsync setting says (the CPU path has no choice).
    fn set_vsync(&mut self, mode: VsyncMode) {
        if let Self::Wgpu(presenter) = self {
            presenter.set_vsync(mode);
        }
    }
}

/// The window scale after `current` on `F4`: 1x, 2x, 3x, then 1x again. A scale whose window
/// would be larger than the monitor (`monitor` physical pixels, the window logical pixels at
/// `scale_factor`) is skipped back to 1x; with no monitor known, the cycle goes on.
fn next_window_scale(
    current: u32,
    base: (u32, u32),
    monitor: Option<(u32, u32)>,
    scale_factor: f64,
) -> u32 {
    let next = match current {
        1 => 2,
        2 => 3,
        _ => 1,
    };
    let Some((width, height)) = monitor else {
        return next;
    };
    let fits = |extent: u32, available: u32| {
        f64::from(extent) * f64::from(next) * scale_factor <= f64::from(available)
    };
    if fits(base.0, width) && fits(base.1, height) {
        next
    } else {
        1
    }
}

/// The desktop host: forwards keyboard input to the engine, ticks it at a fixed
/// rate, and presents each new frame scaled to the window.
pub struct DesktopApp {
    host: EngineHost,
    /// Where the HUD's Copy and Report chips deliver their text (the clipboard, or a file); a
    /// test swaps it so nothing leaves the process.
    copy_sink: fn(&str, bool) -> crate::diagnostics::CopyOutcome,
    input_map: InputMap,
    /// The mouse and the first finger on a touch screen.
    pointer: PointerInput,
    /// Where the mouse last was, in window pixels: a button press carries no
    /// position of its own.
    cursor: Option<(f64, f64)>,
    title: String,
    /// The title the window shows now: [`Self::title`], or what the game set in system string 60.
    title_shown: String,
    /// The window icon, when the game ships one.
    icon: Option<Icon>,
    /// The window size as a multiple of the logical resolution: the opening one, then `F4`'s.
    scale: u32,
    timestep: TimerTicks,
    /// The game's frame rate.
    fps: u32,
    /// The frame-locked schedule, when `--tick-source vsync` applies: ticks run on
    /// presented frames and `timestep` is idle. `None`: the timer schedules ticks.
    vsync: Option<VsyncSteps>,
    /// What the output stream reports, for the HUD; `None` without a low-latency stream.
    audio_probe: Option<crate::audio::AudioProbe>,
    /// The frame generation the settings froze the game on, once that frame was drawn: drawing
    /// it again at every redraw of the open modal is what is skipped.
    frozen_at: Option<u64>,
    /// At least one tick has been simulated: until then the host still shows its state before
    /// `Update()`, which Game.exe never presents (it runs a tick before its first draw).
    has_stepped: bool,
    /// The presentation and pacing switches of the command line.
    options: PacingOptions,
    /// When the host was made: the clock the HUD's frame rate counts by.
    started: Instant,
    presenter: Option<PresenterBackend>,
    /// The frame pacing of this run: the overlay's line, the log and the summary.
    pacing: PacingSession,
    /// How the timer resolution stands, for the facts.
    timer_note: String,
    /// The player's settings, the modal that edits them and the overlay over the game.
    session: SettingsSession,
    /// Where the settings are kept.
    store: SettingsStore,
    /// A Ctrl key is held: no-clip besides the developer setting.
    no_clip_held: bool,
    /// A developer fast-forward key (`F5`, backquote) is held.
    fast_forward_held: bool,
    /// The left button went down on the modal and has not come up: moves drag its sliders.
    modal_mouse: bool,
    /// The fingers whose touch began on the modal.
    modal_touches: Vec<u64>,
    /// The left button went down on the diagnostic panel and has not come up: the window y the
    /// last scrolled line, and the x the rows were last panned, were measured from.
    panel_mouse: Option<(f64, f64)>,
    /// The finger that began on the diagnostic panel, and the window y its last scrolled line
    /// was measured from.
    panel_touch: Option<(u64, (f64, f64))>,
}

/// How the ticks are paced and the note about the timer that goes with it.
pub struct PacingSetup {
    pub options: PacingOptions,
    pub timer_note: String,
}

/// The player's settings as the window starts with them: the session that applies and edits them,
/// and the file they are kept in.
pub struct Preferences {
    pub session: SettingsSession,
    pub store: SettingsStore,
}

impl DesktopApp {
    /// The windowed host: keyboard inputs (command 122 source 3) open the
    /// input box and wait for the player.
    pub fn new(
        mut host: EngineHost,
        title: String,
        icon: Option<Icon>,
        fps: u32,
        scale: u32,
        pacing: PacingSetup,
        preferences: Preferences,
    ) -> Self {
        let PacingSetup {
            options,
            timer_note,
        } = pacing;
        let Preferences { mut session, store } = preferences;
        host.interactive_text_input = true;
        // One game per process: there is no library to return to, so the modal offers to quit.
        session.set_has_launcher(false);
        // The mouse and touch screens drive menus as a finger does on a phone: a click is a
        // tap, a drag or a hover selects, on choice windows and script screens.
        host.touch_navigation = true;
        host.probe_taps = true;
        session.sync_host(&mut host, false);
        host.use_high_res_ui();
        // Stderr as by default, and the log stream when the environment asks for one.
        host.set_warning_sink(Box::new(|msg| {
            eprintln!("warning: {msg}");
            log::warn!("{msg}");
        }));
        // The overlay shows its pacing line from the first frame, zeros until measured.
        host.set_pacing(Some(PacingHud::default()));
        let started = Instant::now();
        let pacing = PacingSession::new(started, options.pacing_log.as_deref());
        Self {
            host,
            input_map: InputMap::new(),
            pointer: PointerInput::new(),
            cursor: None,
            title_shown: title.clone(),
            title,
            icon,
            scale: scale.max(1),
            timestep: TimerTicks::new(fps, Instant::now(), options.spin()),
            fps,
            vsync: None,
            audio_probe: None,
            frozen_at: None,
            has_stepped: false,
            options,
            started,
            presenter: None,
            pacing,
            timer_note,
            session,
            store,
            no_clip_held: false,
            fast_forward_held: false,
            modal_mouse: false,
            modal_touches: Vec::new(),
            panel_mouse: None,
            panel_touch: None,
            copy_sink: crate::diagnostics::copy_text,
        }
    }
}

impl DesktopApp {
    /// Applies the developer keys of `event`: Ctrl held is no-clip (the game
    /// sees the key too), and the HUD's keys open, close and page the
    /// overlay. True when the HUD took the key, so the game must not see it.
    fn hud_input(&mut self, event: &KeyEvent) -> bool {
        let PhysicalKey::Code(code) = event.physical_key else {
            return false;
        };
        if is_no_clip_key(code) {
            self.no_clip_held = event.state.is_pressed();
            self.session.sync_host(&mut self.host, self.no_clip_held);
            return false;
        }
        if is_fast_forward_key(code) {
            self.fast_forward_held = event.state.is_pressed();
            return false;
        }
        let Some(key) = hud_key(code) else {
            return false;
        };
        if !event.state.is_pressed() {
            return false;
        }
        // Holding an arrow pages or scrolls on; the other keys act once per press.
        let paging = matches!(
            key,
            HudKey::PageNext | HudKey::PagePrevious | HudKey::ScrollUp | HudKey::ScrollDown
        );
        if event.repeat && !paging {
            return key != HudKey::Close || self.host.hud.is_open();
        }
        self.host.hud_key(key)
    }

    /// Applies a player's function key: `F11` maximizes the game screen (a
    /// borderless full screen) or restores it, `F12` sends the game back to
    /// its title screen (system variable 120 reads 1 after it).
    fn system_key(&mut self, key: SystemKey) {
        match key {
            SystemKey::ToggleFullscreen => {
                if let Some(presenter) = &self.presenter {
                    let window = presenter.window();
                    let next = window
                        .fullscreen()
                        .is_none()
                        .then_some(Fullscreen::Borderless(None));
                    window.set_fullscreen(next);
                }
            }
            SystemKey::ReturnToTitle => self.host.soft_reset(),
            SystemKey::ChangeScreenSize => self.change_screen_size(),
        }
    }

    /// `F4`: out of full screen when in it, else the window one size larger (1x, 2x, 3x, then 1x
    /// again). A size the monitor cannot hold wraps to 1x.
    fn change_screen_size(&mut self) {
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        let window = presenter.window().clone();
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
            return;
        }
        let base = (
            self.host.framebuffer.width.max(1),
            self.host.framebuffer.height.max(1),
        );
        let monitor = window
            .current_monitor()
            .map(|m| (m.size().width, m.size().height));
        self.scale = next_window_scale(self.scale, base, monitor, window.scale_factor());
        let size = LogicalSize::new(
            base.0.saturating_mul(self.scale),
            base.1.saturating_mul(self.scale),
        );
        // The size may be applied at once, or announced by a `Resized` event later.
        if let Some(applied) = window.request_inner_size(size) {
            presenter.resize(applied);
        }
        window.request_redraw();
    }

    /// Tells the settings what theme the system asks for (`None` when the window cannot say), for
    /// a player whose theme mode is "System".
    fn set_system_theme(&mut self, theme: Option<winit::window::Theme>) {
        self.session
            .set_system_light(theme.map(|theme| theme == winit::window::Theme::Light));
    }

    /// Chooses what paces the ticks for `presenter`'s window: the monitor's refresh rate, where
    /// it reports one, with the schedule that follows. The simulation always runs at the game's
    /// own frame rate (`self.fps`); the display only decides how those ticks are paced.
    fn choose_ticks(&self, presenter: &PresenterBackend) -> (Option<u32>, TickChoice) {
        let reported = presenter
            .window()
            .current_monitor()
            .and_then(|monitor| monitor.refresh_rate_millihertz());
        let refresh = reported.filter(|&mhz| mhz > 0);
        let choice = choose_tick_source(
            self.options.tick_source,
            presenter.waits_for_display(),
            refresh,
            self.fps,
        );
        (refresh, choice)
    }

    /// A window position on the game's screen, through the way the active
    /// presenter drew the game in the window (the margins around it are not
    /// the game). `None` before there is a window.
    fn map_point(&self, position: (f64, f64)) -> Option<MappedPoint> {
        let (view, scene) = self.view()?;
        view.map_extended(position, scene, self.host.resolution())
    }

    /// Where the frame shown is drawn in the window, and the size of the scene it shows in the
    /// game's own pixels (the game's screen, or the wider map "Extend Map" draws around it).
    fn view(&self) -> Option<(wolf_host::ViewRect, (u32, u32))> {
        let presenter = self.presenter.as_ref()?;
        let size = presenter.window().inner_size();
        let frame = self.host.shown_frame();
        let view = view_rect(
            presenter.geometry(),
            (size.width, size.height),
            (frame.width, frame.height),
        );
        Some((view, self.host.scene_size()))
    }

    /// Gives the host the shape of the window when "Extend Map" is on, so it draws the map out
    /// to the window's edges; none otherwise or before the window has a size.
    fn sync_extend_aspect(&mut self) {
        let aspect = self
            .session
            .settings()
            .extend_map
            .then(|| self.window_size())
            .flatten()
            .filter(|&(w, h)| w > 0 && h > 0)
            .map(|(w, h)| w as f32 / h as f32);
        self.host.set_extend_aspect(aspect);
    }

    /// Tells the pointer how big a millimetre is in window pixels and where the game is drawn,
    /// so a swipe step is the same distance at every window size and game resolution. The window
    /// scale factor is 1.0 at 96 dpi, which is what the pixels per millimetre are taken from; a
    /// desktop cannot tell its screen's real size, so this is a stand-in for a touch screen.
    fn feed_pointer_scale(&mut self) {
        let Some((view, screen)) = self.view() else {
            return;
        };
        self.pointer.set_view(&view, screen);
        if let Some(presenter) = &self.presenter {
            #[allow(clippy::cast_possible_truncation)]
            let per_mm = (presenter.window().scale_factor() * 96.0 / 25.4) as f32;
            self.pointer.set_pixels_per_mm(per_mm);
        }
    }
}

impl DesktopApp {
    /// The window's size in pixels, which is the overlay's canvas.
    /// Puts the title the game has set (system string 60) on the window, else the game's own,
    /// when it differs from the one shown.
    fn update_title(&mut self) {
        let wanted = self.host.title_bar().unwrap_or_else(|| self.title.clone());
        if wanted != self.title_shown
            && let Some(presenter) = &self.presenter
        {
            presenter.window().set_title(&wanted);
            self.title_shown = wanted;
        }
    }

    fn window_size(&self) -> Option<(u32, u32)> {
        let size = self.presenter.as_ref()?.window().inner_size();
        Some((size.width, size.height))
    }

    /// Lets go of every key and finger the game holds: the modal is about to take the input.
    fn release_game_input(&mut self) {
        self.input_map.release_all();
        self.pointer.release_all();
    }

    /// What has to follow a change the player made in the modal, or its opening or closing:
    /// the host takes the settings, the file is written, and a closed modal hands back the
    /// keys. `was_open` is whether the modal was open before the input.
    fn settings_touched(&mut self, was_open: bool) {
        let is_open = self.session.is_open();
        if is_open && !was_open {
            self.release_game_input();
        }
        self.session.sync_host(&mut self.host, self.no_clip_held);
        // Dragging a slider saves once, when the button or finger comes up; a closed modal saves
        // whatever is left.
        let held = self.modal_mouse || !self.modal_touches.is_empty();
        if self.session.take_save(held && is_open) {
            self.store.save(self.session.settings());
        }
        // "Export Logs": easywolf.log goes to the game's folder and the modal says where.
        if self.session.take_log_export() {
            let status = crate::diagnostics::export_logs(Some(self.title.clone()));
            self.session.set_export_status(status);
        }
        self.drain_hud_copy();
        // "Quit Game" (the desktop has no launcher): the game ends and the app with it.
        // The edits are written first, whatever a held button deferred.
        if self.session.take_return_to_launcher() {
            if self.session.take_save(false) {
                self.store.save(self.session.settings());
            }
            self.host.should_exit = true;
        }
        if let Some(presenter) = &self.presenter {
            presenter.window().request_redraw();
        }
    }

    /// The Developer HUD's Copy and Report chips: the clipboard, or a file beside the logs. The
    /// chip then shows the outcome. True when a request was served.
    fn drain_hud_copy(&mut self) -> bool {
        let Some(clip) = self.session.take_hud_copy() else {
            return false;
        };
        let outcome = (self.copy_sink)(
            &clip.text,
            clip.copy == wolf_host::slint_hud::HudCopy::Report,
        );
        self.session.set_hud_copy_status(clip.copy, outcome.note());
        if let Some(presenter) = &self.presenter {
            presenter.window().request_redraw();
        }
        true
    }

    /// A key for the settings modal: `F2` opens and closes it, and while it is open it takes
    /// every key (the game and the developer HUD see none). True when the key was taken. Releases
    /// are not: they still reach the game's key map, so no key stays held.
    fn settings_key(&mut self, code: KeyCode, pressed: bool, repeat: bool) -> bool {
        let was_open = self.session.is_open();
        if !pressed {
            return false;
        }
        if !was_open && (!is_toggle_key(code) || self.host.text_entry.is_some()) {
            return false;
        }
        if is_toggle_key(code) {
            if !repeat {
                self.session.toggle();
                self.settings_touched(was_open);
            }
            return true;
        }
        if let Some(nav) = nav_key(code)
            && (!repeat || repeats(nav))
        {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
        true
    }

    /// A press at window position `position` on a window of `size`: the gear opens the modal and
    /// a press on the open modal edits it. True when the settings took the press.
    fn settings_press(&mut self, position: (f64, f64), size: (u32, u32)) -> bool {
        let was_open = self.session.is_open();
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0 as i32, position.1 as i32);
        let taken = self.session.press(x, y, size.0, size.1);
        if taken {
            self.settings_touched(was_open);
        }
        taken
    }

    /// The left mouse button went down (`pressed`) or came up, on a window of `size`. True when
    /// the settings took it.
    fn settings_mouse(&mut self, pressed: bool, size: (u32, u32)) -> bool {
        if !pressed {
            if std::mem::take(&mut self.modal_mouse) {
                // Lifting is what activates a button, a switch or a tab.
                if let Some((x, y)) = self.cursor {
                    #[allow(clippy::cast_possible_truncation)]
                    self.session.release(x as i32, y as i32, size.0, size.1);
                }
                let open = self.session.is_open();
                self.settings_touched(open);
                return true;
            }
            return false;
        }
        let Some(position) = self.cursor else {
            return false;
        };
        // A press on the open modal is always taken; counting it as held first defers the save
        // of a slider press until the button is up.
        self.modal_mouse = self.session.is_open();
        let taken = self.settings_press(position, size);
        self.modal_mouse = taken;
        taken
    }

    /// The pointer moved with the left button held on the modal: a drag over a slider.
    fn settings_drag(&mut self, position: (f64, f64), size: (u32, u32)) {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0 as i32, position.1 as i32);
        if self.session.drag(x, y, size.0, size.1) {
            let open = self.session.is_open();
            self.settings_touched(open);
        }
    }

    /// A press at window position `position` on a window of `size` while the diagnostic panel
    /// is open: the panel takes every one, so the game never sees it.
    fn panel_press(&mut self, position: (f64, f64), size: (u32, u32)) -> bool {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0 as i32, position.1 as i32);
        let taken = self.host.hud.handle_click(x, y, size.0, size.1);
        if taken {
            // Slint sees the press on the next sync; serve a Copy or Report chip right away.
            self.session.sync_host(&mut self.host, self.no_clip_held);
            self.drain_hud_copy();
            if let Some(presenter) = &self.presenter {
                presenter.window().request_redraw();
            }
        }
        taken
    }

    /// The pointer or finger that pressed the panel moved to window `position`, from which
    /// `anchor` (x, y) was the last pan and the last line's start: scrolls a line per few pixels
    /// down, or pans a few characters per few pixels sideways, whichever way it went further.
    /// Returns the anchor to keep.
    fn panel_drag(&mut self, anchor: (f64, f64), position: (f64, f64)) -> (f64, f64) {
        #[allow(clippy::cast_possible_truncation)]
        let (dx, dy) = (
            (position.0 - anchor.0) as i32,
            (position.1 - anchor.1) as i32,
        );
        let (moved, kept) = if dx.abs() > dy.abs() {
            (
                self.host.hud_pan(dx, self.session.hud_max_pan()),
                (position.0, anchor.1),
            )
        } else {
            (self.host.hud_drag(dy), (anchor.0, position.1))
        };
        if moved {
            if let Some(presenter) = &self.presenter {
                presenter.window().request_redraw();
            }
            kept
        } else {
            anchor
        }
    }

    /// A touch while the diagnostic panel is open: true when the panel owns this finger (it
    /// began while the panel was open), so the game never sees it.
    fn panel_touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        position: (f64, f64),
        size: (u32, u32),
    ) -> bool {
        match phase {
            TouchPhase::Started if self.host.hud.is_open() => {
                self.panel_touch = Some((id, position));
                self.panel_press(position, size);
                true
            }
            TouchPhase::Moved if self.panel_touch.is_some_and(|(held, _)| held == id) => {
                if let Some((_, anchor)) = self.panel_touch {
                    let anchor = self.panel_drag(anchor, position);
                    self.panel_touch = Some((id, anchor));
                }
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled
                if self.panel_touch.is_some_and(|(held, _)| held == id) =>
            {
                self.panel_touch = None;
                true
            }
            _ => false,
        }
    }

    /// A touch for the settings, on a window of `size`: true when the settings own this finger
    /// (it began on the gear or the modal), so the game never sees it.
    fn settings_touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        position: (f64, f64),
        size: (u32, u32),
    ) -> bool {
        match phase {
            TouchPhase::Started => {
                if self.settings_press(position, size) {
                    if self.session.is_open() {
                        self.modal_touches.push(id);
                    }
                    return true;
                }
                false
            }
            TouchPhase::Moved if self.modal_touches.contains(&id) => {
                self.settings_drag(position, size);
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled if self.modal_touches.contains(&id) => {
                self.modal_touches.retain(|touch| *touch != id);
                if phase == TouchPhase::Ended {
                    #[allow(clippy::cast_possible_truncation)]
                    self.session
                        .release(position.0 as i32, position.1 as i32, size.0, size.1);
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
}

impl ApplicationHandler for DesktopApp {
    /// The window and its GPU surface go while the event loop still holds
    /// the display connection: dropped after it (with the app, once
    /// `run_app` returns), the surface talks to a closed connection.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if self.session.has_unsaved() {
            self.store.save(self.session.settings());
        }
        self.presenter = None;
        self.pacing.finish();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_some() {
            return;
        }
        let size = LogicalSize::new(
            self.host.framebuffer.width.saturating_mul(self.scale),
            self.host.framebuffer.height.saturating_mul(self.scale),
        );
        let mut attributes = WindowAttributes::default()
            .with_title(&self.title_shown)
            .with_inner_size(size)
            .with_decorations(true);
        if self.icon.is_some() {
            attributes = attributes.with_window_icon(self.icon.clone());
        }
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                eprintln!("Failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        let presentation = self.host.presentation();
        let frame_size = (presentation.width, presentation.height);
        match PresenterBackend::new(
            window,
            frame_size,
            self.options.renderer,
            PresenterSettings::from(&self.options),
        ) {
            Ok(presenter) => {
                let (refresh, choice) = self.choose_ticks(&presenter);
                if let Some(notice) = &choice.notice {
                    eprintln!("notice: {notice}");
                }
                let facts_choice = choice.clone();
                self.vsync = choice.vsync;
                let mut facts = self.display_facts(&presenter, refresh, &facts_choice);
                if let Some(path) = self.pacing.log_path() {
                    facts.push("pacing log", path.display().to_string());
                }
                println!("  Display:");
                for (label, value) in &facts.entries {
                    println!("    {label}: {value}");
                }
                self.pacing.set_facts(facts);
                presenter.window().request_redraw();
                let theme = presenter.window().theme();
                self.presenter = Some(presenter);
                self.set_system_theme(theme);
                self.timestep.reset(Instant::now());
                if let Some(steps) = &mut self.vsync {
                    steps.reset();
                }
            }
            Err(e) => {
                eprintln!("Failed to create presenter: {e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ThemeChanged(theme) => {
                self.set_system_theme(Some(theme));
                if let Some(presenter) = &self.presenter {
                    presenter.window().request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.pacing.note_input(Instant::now());
                // The input box takes the presses while it is open; releases
                // still reach the gamepad map so no key stays held.
                let settings_code = match event.physical_key {
                    PhysicalKey::Code(code) => Some(code),
                    PhysicalKey::Unidentified(_) => None,
                };
                if let Some(code) = settings_code
                    && self.settings_key(code, event.state.is_pressed(), event.repeat)
                {
                    // The modal took the key.
                } else if self.session.is_open() {
                    // A release while the modal is open: the game's key map only lets go.
                    self.input_map.handle_key(event.physical_key, event.state);
                } else if self.host.text_entry.is_some() && event.state.is_pressed() {
                    if let Some(key) =
                        entry_key(&event.logical_key, event.text.as_deref(), event.repeat)
                    {
                        self.host.text_entry_key(key);
                    }
                } else if let Some(key) = settings_code.and_then(system_key) {
                    // F4, F11 and F12 are the window's and the game's, never the game's keys.
                    if event.state.is_pressed() && !event.repeat {
                        self.system_key(key);
                    }
                } else if !self.hud_input(&event) && !event.repeat {
                    // The OS's typematic repeat is not a press: the game has its own key
                    // repeat (system variables 59 / 60), and a held key must not answer
                    // every message as a fresh press.
                    self.input_map.handle_key(event.physical_key, event.state);
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.host.text_entry_key(EntryKey::Text(text)),
            // What the input method is composing shows in the box, underlined, until it commits.
            WindowEvent::Ime(Ime::Preedit(text, selected)) => {
                self.host.text_entry_compose(text, selected);
            }
            // The input method went away mid-composition: its candidate text goes with it.
            WindowEvent::Ime(Ime::Disabled) => {
                self.host.text_entry_compose(String::new(), None);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let position = (position.x, position.y);
                self.cursor = Some(position);
                if let Some(anchor) = self.panel_mouse {
                    self.panel_mouse = Some(self.panel_drag(anchor, position));
                } else if !self.session.is_open() {
                    // The mouse moving, a button down or not, is the click's, the drag's and the
                    // hover's of a choice window or a script screen.
                    self.feed_pointer_scale();
                    self.pointer.cursor(self.map_point(position));
                    self.host.assist_drag(&mut self.pointer);
                } else if self.modal_mouse
                    && let Some(size) = self.window_size()
                {
                    self.settings_drag(position, size);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.pacing.note_input(Instant::now());
                let pressed = state == ElementState::Pressed;
                if button == MouseButton::Left && !pressed && self.panel_mouse.take().is_some() {
                    // The panel's press ends here.
                } else if button == MouseButton::Left
                    && pressed
                    && !self.session.is_open()
                    && self.host.hud.is_open()
                    && let Some(position) = self.cursor
                    && let Some(size) = self.window_size()
                {
                    self.panel_mouse = Some(position);
                    self.panel_press(position, size);
                } else if self.host.hud.is_open() && !self.session.is_open() {
                    // The panel covers the window: no other button reaches the game.
                } else if button == MouseButton::Left
                    && let Some(size) = self.window_size()
                    && self.settings_mouse(pressed, size)
                {
                    // The gear or the modal took the button.
                } else if self.session.is_open() {
                    // The modal covers the window: no other button reaches the game.
                } else if let Some(bit) = button_bit(button) {
                    self.feed_pointer_scale();
                    let at = self.cursor.and_then(|position| self.map_point(position));
                    self.pointer.button(bit, pressed, at);
                    self.host.assist_drag(&mut self.pointer);
                    // A click that lifted without wandering is a tap, as a finger's is.
                    if !pressed && let Some(tap) = self.pointer.take_tap() {
                        self.host.assist_tap(tap);
                    }
                }
            }
            // The mouse left the window: it hovers nothing now.
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                if !self.session.is_open() {
                    self.pointer.cursor(None);
                    self.host.assist_drag(&mut self.pointer);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.session.is_open() {
                    // The open modal scrolls its page under the pointer.
                    if let Some((x, y)) = self.cursor
                        && let Some(size) = self.window_size()
                    {
                        let (dx, dy) = wheel_pixels(delta);
                        #[allow(clippy::cast_possible_truncation)]
                        let (x, y) = (x.round() as i32, y.round() as i32);
                        if self.session.scroll(x, y, dx, dy, size.0, size.1)
                            && let Some(presenter) = &self.presenter
                        {
                            presenter.window().request_redraw();
                        }
                    }
                } else {
                    let notches = match delta {
                        MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                        MouseScrollDelta::PixelDelta(position) => position.y / 20.0,
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    let notches = notches.round() as i32;
                    if notches != 0 && self.host.hud.is_open() {
                        // A notch up is toward the top of the list.
                        self.host.hud_scroll(-notches);
                    } else {
                        // The game's own: system variable 76 collects it.
                        self.pointer.add_wheel(notches);
                    }
                }
            }
            // A touch screen: the first finger on the game is the left button,
            // or the right one after a long press.
            WindowEvent::Touch(touch) => {
                self.pacing.note_input(Instant::now());
                if !self.session.is_open()
                    && let Some(size) = self.window_size()
                    && self.panel_touch(
                        touch.id,
                        touch.phase,
                        (touch.location.x, touch.location.y),
                        size,
                    )
                {
                    return;
                }
                if let Some(size) = self.window_size()
                    && self.settings_touch(
                        touch.id,
                        touch.phase,
                        (touch.location.x, touch.location.y),
                        size,
                    )
                {
                    return;
                }
                if self.session.is_open() {
                    // The modal covers the window: a finger that did not begin on it is ignored.
                    return;
                }
                self.feed_pointer_scale();
                let at = self.map_point((touch.location.x, touch.location.y));
                match touch.phase {
                    TouchPhase::Started => {
                        self.pointer.touch_start(touch.id, at);
                        // Touching a choice row highlights it at once.
                        self.host.assist_drag(&mut self.pointer);
                    }
                    TouchPhase::Moved => {
                        self.pointer.touch_move(touch.id, at);
                        self.host.assist_drag(&mut self.pointer);
                    }
                    TouchPhase::Ended => {
                        self.pointer.touch_end(touch.id);
                        self.host.assist_drag(&mut self.pointer);
                        if let Some(tap) = self.pointer.take_tap() {
                            self.host.assist_tap(tap);
                        }
                    }
                    TouchPhase::Cancelled => {
                        self.pointer.touch_cancel(touch.id);
                        self.host.assist_drag(&mut self.pointer);
                    }
                }
            }
            // Releases are not delivered while unfocused; never leave keys stuck.
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.no_clip_held = false;
                    self.fast_forward_held = false;
                    self.session.sync_host(&mut self.host, false);
                    self.input_map.release_all();
                    self.pointer.release_all();
                    self.modal_mouse = false;
                    self.modal_touches.clear();
                    if self.session.take_save(false) {
                        self.store.save(self.session.settings());
                    }
                }
                self.host.set_window_active(focused);
            }
            WindowEvent::Resized(size) => {
                if let Some(presenter) = &mut self.presenter {
                    presenter.resize(size);
                    presenter.window().request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                // Frame-locked ticks run first, so the frame shows their result.
                let locked = self.vsync.as_mut().map(|steps| {
                    let due = steps.next_due();
                    (due, steps.frame(Instant::now()))
                });
                if let Some((due, ticks)) = locked {
                    self.run_ticks(ticks, due.unwrap_or_else(Instant::now));
                }
                self.ensure_first_tick();
                self.sync_extend_aspect();
                // The settings stand the game still: the frame shown is the one it froze on, drawn
                // once, not again at every frame of a drag on the modal.
                let frozen = self.session.freezes_game();
                let draw = !frozen || self.frozen_at != Some(self.host.frame_generation());
                let mut rendered = Duration::ZERO;
                if draw {
                    let began = Instant::now();
                    self.host.render();
                    rendered = began.elapsed();
                    self.host.record_draw(rendered);
                }
                self.frozen_at = frozen.then(|| self.host.frame_generation());
                if let Some(presenter) = &mut self.presenter {
                    presenter.set_look(ScaleLook::of(&self.options, self.session.settings()));
                    presenter.set_vsync(self.session.settings().vsync_mode);
                    let size = presenter.window().inner_size();
                    let detailed = self.session.settings().hud_mode == HudMode::Detailed;
                    self.host.set_audio_telemetry(
                        self.audio_probe
                            .as_ref()
                            .map(crate::audio::AudioProbe::telemetry),
                    );
                    let stats = self.host.overlay_stats(detailed);
                    self.session.compose_with_host(
                        size.width,
                        size.height,
                        &stats,
                        Some(&self.host),
                    );
                    let timing = presenter.present(&self.host, self.session.layer());
                    if timing.shown {
                        if draw {
                            self.pacing.note_render(rendered);
                        }
                        let figures = self.pacing.frame_presented(
                            Instant::now(),
                            timing,
                            self.host.hud.is_open(),
                        );
                        if let Some(figures) = figures {
                            self.host.set_pacing(Some(figures));
                        }
                    }
                    // The present waits for the display, which paces the next frame; a
                    // minimized window has nothing to wait for and restarts on a resize.
                    if locked.is_some() && size.width > 0 && size.height > 0 {
                        presenter.window().request_redraw();
                    }
                }
            }
            _ => {}
        }
    }

    /// Runs the ticks that are due, requests a redraw if any ran, and sleeps
    /// until the next one. With frame-locked ticks the redraws drive the game and
    /// this only waits for events.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_none() {
            return;
        }
        let wake = if self.vsync.is_some() {
            None
        } else {
            let due = self.timestep.next_tick();
            let (ticks, wake) = self.timestep.due(Instant::now(), &SystemWaitClock);
            if ticks > 0 {
                self.run_ticks(ticks, due);
                if let Some(presenter) = &self.presenter {
                    presenter.window().request_redraw();
                }
            }
            Some(wake)
        };
        if self.host.should_exit {
            event_loop.exit();
            return;
        }
        // A switch still sliding on the open modal asks for frames.
        if self.session.is_animating()
            && let Some(presenter) = &self.presenter
        {
            presenter.window().request_redraw();
        }
        event_loop.set_control_flow(match wake {
            Some(wake) => ControlFlow::WaitUntil(wake),
            None => ControlFlow::Wait,
        });
    }
}

impl DesktopApp {
    /// The display, GPU and schedule facts the pacing summary starts with, and the
    /// boot log prints.
    fn display_facts(
        &self,
        presenter: &PresenterBackend,
        refresh_millihertz: Option<u32>,
        choice: &TickChoice,
    ) -> DisplayFacts {
        let mut facts = DisplayFacts::default();
        let monitor = presenter.window().current_monitor();
        facts.push(
            "monitor",
            describe_monitor(
                monitor.and_then(|monitor| monitor.name()).as_deref(),
                refresh_millihertz,
            ),
        );
        facts.push("game frame rate", format!("{} fps", self.fps));
        for (label, value) in presenter.describe() {
            facts.push(label, value);
        }
        facts.push("timer resolution", self.timer_note.clone());
        facts.push(
            "timer wait",
            format!(
                "sleep, then spin the last {} ms",
                self.options.spin().as_millis()
            ),
        );
        facts.push(
            "tick source",
            describe_tick_source(self.options.tick_source, choice),
        );
        facts
    }

    /// Reads the output stream's figures for the HUD from `probe` from now on.
    pub fn set_audio_probe(&mut self, probe: Option<crate::audio::AudioProbe>) {
        self.audio_probe = probe;
    }

    /// Runs one tick when none has run yet, so the first frame drawn is the one after the first
    /// `Update()` and not the bare initial map (a one-frame flash of Map 0 before the title).
    fn ensure_first_tick(&mut self) {
        if !self.has_stepped {
            self.run_ticks(1, Instant::now());
        }
    }

    /// Simulates `ticks` ticks with the input the window has seen so far; the first
    /// was scheduled for `first_due`.
    fn run_ticks(&mut self, ticks: u32, first_due: Instant) {
        // The modal holds the game still: no tick, so neither the event VM nor a timer advances.
        // The ticks that were due are dropped, not caught up on after it closes.
        if ticks == 0 || self.session.freezes_game() {
            return;
        }
        // The F1 panel holds the game still too (a cutscene video must not run out behind it), but
        // still serves its own presses, which is how a backdrop press closes it.
        if self.host.hud.is_open() {
            self.session.sync_host(&mut self.host, self.no_clip_held);
            self.drain_hud_copy();
            return;
        }
        self.session.sync_host(&mut self.host, self.no_clip_held);
        self.pointer.set_long_press_ms(self.host.long_press_ms);
        self.pointer
            .set_touch_conversion(self.host.touch_conversion());
        let typing = self.host.text_entry.is_some();
        // A finger resting on the game turns into a right click.
        self.pointer.advance(self.timestep.elapsed(ticks));
        self.host.input = InputSnapshot {
            mouse: self.pointer.mouse(),
            // Taps made and released since the last tick still count for this one.
            ..self.input_map.sample_and_clear()
        };
        self.has_stepped = true;
        let began = Instant::now();
        // The developer fast-forward runs several ticks for each one that is due.
        let simulated = ticks.saturating_mul(self.session.tick_multiplier(self.fast_forward_held));
        for _ in 0..simulated {
            self.host.step();
        }
        let now = Instant::now();
        self.host.record_ticks(
            now.saturating_duration_since(self.started),
            simulated,
            now - began,
        );
        self.pacing.note_ticks(
            first_due,
            self.timestep.elapsed(1),
            began,
            ticks,
            now - began,
        );
        // A click made between ticks has now been seen by one.
        self.pointer.end_frame();
        self.update_title();
        // An input box opened: keys held until now are let go, and the
        // input method may compose text for it.
        let opened = self.host.text_entry.is_some();
        if opened != typing {
            if opened {
                self.input_map.release_all();
                self.pointer.release_all();
            }
            if let Some(presenter) = &self.presenter {
                presenter.window().set_ime_allowed(opened);
            }
        }
    }
}

/// A turn of the mouse wheel in pixels: a notch (a line) is 48 of them, a trackpad's own pixel
/// deltas as they come. A turn away from the player is positive.
fn wheel_pixels(delta: MouseScrollDelta) -> (f32, f32) {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => (x * 48.0, y * 48.0),
        #[allow(clippy::cast_possible_truncation)]
        MouseScrollDelta::PixelDelta(position) => (position.x as f32, position.y as f32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::Cell;

    /// Runs `select_renderer` with stub backends; returns the choice (`"wgpu"` /
    /// `"softbuffer"`, or the error) and whether each backend was tried.
    fn select(
        preference: RendererChoice,
        wgpu_ok: bool,
        softbuffer_ok: bool,
    ) -> (Result<&'static str, String>, bool, bool) {
        let (tried_wgpu, tried_softbuffer) = (Cell::new(false), Cell::new(false));
        let chosen = select_renderer(
            preference,
            || {
                tried_wgpu.set(true);
                if wgpu_ok {
                    Ok("wgpu")
                } else {
                    Err("no adapter".to_string())
                }
            },
            || {
                tried_softbuffer.set(true);
                if softbuffer_ok {
                    Ok("softbuffer")
                } else {
                    Err("no display".to_string())
                }
            },
        )
        .map(|chosen| match chosen {
            Chosen::Wgpu(name) | Chosen::Softbuffer(name) => name,
        });
        (chosen, tried_wgpu.get(), tried_softbuffer.get())
    }

    #[test]
    fn software_preference_never_tries_wgpu() {
        assert_eq!(
            select(RendererChoice::Software, true, true),
            (Ok("softbuffer"), false, true)
        );
    }

    #[test]
    fn wgpu_preference_propagates_an_initialization_failure() {
        assert_eq!(
            select(RendererChoice::Wgpu, true, true),
            (Ok("wgpu"), true, false)
        );
        assert_eq!(
            select(RendererChoice::Wgpu, false, true),
            (Err("no adapter".to_string()), true, false)
        );
    }

    #[test]
    fn auto_prefers_wgpu_and_falls_back_to_softbuffer() {
        assert_eq!(
            select(RendererChoice::Auto, true, true),
            (Ok("wgpu"), true, false)
        );
        assert_eq!(
            select(RendererChoice::Auto, false, true),
            (Ok("softbuffer"), true, true)
        );
    }

    #[test]
    fn auto_reports_the_softbuffer_error_when_both_fail() {
        assert_eq!(
            select(RendererChoice::Auto, false, false),
            (Err("no display".to_string()), true, true)
        );
    }

    // The settings modal, driven without a window: the key, press and touch methods of the app
    // are the whole routing, and the window only supplies a size.

    use std::path::PathBuf;
    use wolf_core::RecordingAudio;
    use wolf_host::{AssetLoader, PlayerSettings, SettingsTab};

    struct Rig {
        app: DesktopApp,
        audio: RecordingAudio,
        path: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.path.parent().unwrap());
        }
    }

    fn rig_with(tag: &str, settings: PlayerSettings) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "easywolf-app-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("easywolf").join("settings.ini");
        let store = SettingsStore::new(path.clone());
        let mut session = SettingsSession::new(settings);
        let audio = RecordingAudio::new();
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.set_audio(session.wrap_audio(Box::new(audio.clone())));
        let app = DesktopApp::new(
            host,
            "test".to_owned(),
            None,
            60,
            2,
            PacingSetup {
                options: PacingOptions::default(),
                timer_note: String::new(),
            },
            Preferences { session, store },
        );
        Rig { app, audio, path }
    }

    fn rig(tag: &str) -> Rig {
        rig_with(tag, PlayerSettings::default())
    }

    #[test]
    fn the_first_frame_is_drawn_after_one_tick() {
        let mut rig = rig("first-tick");
        assert!(!rig.app.has_stepped);
        // A redraw before any tick is due still simulates one.
        rig.app.ensure_first_tick();
        assert!(rig.app.has_stepped);
        // Later redraws leave the pacing to the schedule: no extra tick.
        let before = rig.app.host.frame_generation();
        rig.app.ensure_first_tick();
        assert_eq!(rig.app.host.frame_generation(), before);
    }

    #[test]
    fn a_tick_held_by_the_settings_modal_is_not_a_first_tick() {
        let mut rig = rig("first-tick-frozen");
        assert!(key(&mut rig.app, KeyCode::F2));
        assert!(rig.app.session.freezes_game());
        rig.app.ensure_first_tick();
        assert!(!rig.app.has_stepped);
        // Closed again, the next redraw runs it.
        assert!(key(&mut rig.app, KeyCode::F2));
        rig.app.ensure_first_tick();
        assert!(rig.app.has_stepped);
    }

    fn key(app: &mut DesktopApp, code: KeyCode) -> bool {
        app.settings_key(code, true, false)
    }

    fn open_tab(app: &mut DesktopApp, tab: SettingsTab) {
        if !app.session.is_open() {
            assert!(key(app, KeyCode::F2));
        }
        for _ in 0..8 {
            if app.session.overlay().active_tab() == Some(tab) {
                return;
            }
            assert!(key(app, KeyCode::Tab));
        }
        panic!("no way to {tab:?}");
    }

    const WINDOW: (u32, u32) = (1280, 720);

    #[test]
    fn f2_toggles_the_modal_and_a_held_key_does_not_flicker_it() {
        let mut rig = rig("f2");
        let app = &mut rig.app;
        assert!(!app.session.is_open());
        assert!(key(app, KeyCode::F2));
        assert!(app.session.is_open());
        // Holding F2 repeats the press; the modal stays as the first press left it.
        assert!(app.settings_key(KeyCode::F2, true, true));
        assert!(app.session.is_open());
        // A release is nobody's but the key map's.
        assert!(!app.settings_key(KeyCode::F2, false, false));
        assert!(key(app, KeyCode::F2));
        assert!(!app.session.is_open());
    }

    #[test]
    fn a_closed_modal_leaves_every_other_key_to_the_game() {
        let mut rig = rig("closed-keys");
        for code in [
            KeyCode::KeyZ,
            KeyCode::Escape,
            KeyCode::ArrowLeft,
            KeyCode::Tab,
            KeyCode::KeyR,
            KeyCode::F1,
        ] {
            assert!(!key(&mut rig.app, code), "{code:?}");
        }
        assert!(!rig.app.session.is_open());
    }

    #[test]
    fn f4_cycles_the_window_scale_and_wraps_where_the_monitor_ends() {
        let base = (640, 480);
        let hd = Some((1920, 1080));
        assert_eq!(next_window_scale(1, base, hd, 1.0), 2);
        assert_eq!(
            next_window_scale(2, base, hd, 1.0),
            1,
            "3x is 1920x1440, too tall"
        );
        assert_eq!(next_window_scale(2, base, Some((2560, 1600)), 1.0), 3);
        assert_eq!(next_window_scale(3, base, hd, 1.0), 1);
        assert_eq!(next_window_scale(1, base, None, 1.0), 2);
        assert_eq!(next_window_scale(2, base, None, 1.0), 3);
        // The monitor is in physical pixels, the window in logical ones.
        assert_eq!(next_window_scale(1, base, hd, 1.5), 1, "2x is 1920x1440");
        assert_eq!(next_window_scale(1, base, Some((2560, 1600)), 1.25), 2);
        assert_eq!(next_window_scale(2, (320, 240), hd, 1.0), 3);
    }

    #[test]
    fn an_open_modal_takes_every_key_and_lets_the_game_go() {
        let mut rig = rig("capture");
        let app = &mut rig.app;
        app.input_map
            .handle_key(PhysicalKey::Code(KeyCode::Enter), ElementState::Pressed);
        assert!(app.input_map.snapshot.action);
        assert!(key(app, KeyCode::F2));
        assert!(
            !app.input_map.snapshot.action,
            "opening lets go of held keys"
        );
        // Mapped, unmapped and the developer HUD's keys: none reaches the game.
        for code in [
            KeyCode::ArrowDown,
            KeyCode::KeyZ,
            KeyCode::KeyW,
            KeyCode::KeyC,
            KeyCode::F1,
            KeyCode::F9,
        ] {
            assert!(key(app, code), "{code:?}");
        }
        assert!(!app.input_map.snapshot.action && !app.input_map.snapshot.down);
        assert!(!app.host.hud.is_open());
        // Escape is Back: it closes, and the next Escape belongs to the game again.
        assert!(key(app, KeyCode::Escape));
        assert!(!app.session.is_open());
        assert!(!key(app, KeyCode::Escape));
    }

    #[test]
    fn a_repeating_confirm_acts_once_but_a_repeating_arrow_keeps_going() {
        let mut rig = rig("repeat");
        let app = &mut rig.app;
        open_tab(app, SettingsTab::Audio);
        assert!(app.settings_key(KeyCode::ArrowLeft, true, false));
        assert!(app.settings_key(KeyCode::ArrowLeft, true, true));
        assert_eq!(app.session.settings().master_volume, 90);
        // Reset repeats are swallowed: the first press reset the tab, the repeats do nothing.
        assert!(app.settings_key(KeyCode::Delete, true, false));
        assert_eq!(app.session.settings().master_volume, 100);
        assert!(app.settings_key(KeyCode::ArrowLeft, true, false));
        assert!(app.settings_key(KeyCode::Delete, true, true));
        assert_eq!(app.session.settings().master_volume, 95);
    }

    #[test]
    fn the_simulation_stands_still_while_the_modal_is_open() {
        let mut rig = rig("freeze");
        let app = &mut rig.app;
        let began = app.host.tick_count;
        app.run_ticks(3, Instant::now());
        assert_eq!(app.host.tick_count, began + 3);
        assert!(key(app, KeyCode::F2));
        app.run_ticks(5, Instant::now());
        assert_eq!(app.host.tick_count, began + 3, "no tick while open");
        assert!(key(app, KeyCode::F2));
        app.run_ticks(2, Instant::now());
        assert_eq!(app.host.tick_count, began + 5, "and it goes on after");
    }

    #[test]
    fn the_simulation_stands_still_while_the_hud_is_open() {
        let mut rig = rig("hud-freeze");
        let app = &mut rig.app;
        let began = app.host.tick_count;
        app.run_ticks(2, Instant::now());
        assert_eq!(app.host.tick_count, began + 2);
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        app.run_ticks(5, Instant::now());
        assert_eq!(
            app.host.tick_count,
            began + 2,
            "no tick while the HUD is open"
        );
        assert!(app.host.hud_key(HudKey::Close));
        assert!(!app.host.hud.is_open());
        app.run_ticks(3, Instant::now());
        assert_eq!(app.host.tick_count, began + 5, "and it goes on after");
    }

    #[test]
    fn the_volume_sliders_reach_the_playing_music_and_the_file() {
        let mut rig = rig("volume");
        rig.app
            .host
            .audio
            .play_bgm(&wolf_core::BgmTrack::from_percents(
                "BGM/a.ogg".into(),
                100,
                100,
            ));
        assert_eq!(rig.audio.log().bgm.unwrap().volume, 1.0);

        open_tab(&mut rig.app, SettingsTab::Audio);
        // Master volume is the first row, BGM the second: 100 -> 95 and 100 -> 90.
        assert!(key(&mut rig.app, KeyCode::ArrowLeft));
        assert!(key(&mut rig.app, KeyCode::ArrowDown));
        assert!(key(&mut rig.app, KeyCode::ArrowLeft));
        assert!(key(&mut rig.app, KeyCode::ArrowLeft));
        let settings = rig.app.session.settings().clone();
        assert_eq!((settings.master_volume, settings.bgm_volume), (95, 90));
        let level = *rig
            .audio
            .log()
            .bgm_levels
            .last()
            .expect("the music followed");
        assert!((level - 0.95 * 0.90).abs() < 1e-5, "{level}");

        // A keyboard edit is on disk already; closing the modal leaves the same file.
        assert_eq!(PlayerSettings::load(&rig.path).master_volume, 95);
        assert!(key(&mut rig.app, KeyCode::Escape));
        let saved = PlayerSettings::load(&rig.path);
        assert_eq!((saved.master_volume, saved.bgm_volume), (95, 90));
        assert!(!rig.app.session.has_unsaved());
    }

    #[test]
    fn settings_saved_by_one_run_are_the_next_runs_start() {
        let mut first = rig("restart");
        open_tab(&mut first.app, SettingsTab::Audio);
        assert!(key(&mut first.app, KeyCode::ArrowLeft));
        let path = first.path.clone();
        // A second app over the same file starts with what the first saved.
        let loaded = SettingsStore::new(path).load();
        let second = rig_with("restart-2", loaded);
        assert_eq!(second.app.session.settings().master_volume, 95);
    }

    #[test]
    fn saved_developer_no_clip_is_in_force_from_the_start_and_ctrl_adds_to_it() {
        let saved = rig_with(
            "no-clip",
            PlayerSettings {
                developer_options: true,
                no_clip: true,
                ..PlayerSettings::default()
            },
        );
        assert!(saved.app.host.events.world.no_clip);
        let locked = rig_with(
            "no-clip-locked",
            PlayerSettings {
                no_clip: true,
                ..PlayerSettings::default()
            },
        );
        assert!(
            !locked.app.host.events.world.no_clip,
            "locked developer gate"
        );
        let mut plain = rig("no-clip-ctrl");
        plain.app.no_clip_held = true;
        plain.app.run_ticks(1, Instant::now());
        assert!(plain.app.host.events.world.no_clip);
        plain.app.no_clip_held = false;
        plain.app.run_ticks(1, Instant::now());
        assert!(!plain.app.host.events.world.no_clip);
    }

    #[test]
    fn the_fast_forward_key_multiplies_the_ticks_of_a_frame_when_unlocked() {
        let mut unlocked = rig_with(
            "fast-forward",
            PlayerSettings {
                developer_options: true,
                fast_forward_speed: 4,
                ..PlayerSettings::default()
            },
        );
        let app = &mut unlocked.app;
        app.run_ticks(2, Instant::now());
        assert_eq!(app.host.tick_count, 2);
        app.fast_forward_held = true;
        app.run_ticks(2, Instant::now());
        assert_eq!(app.host.tick_count, 2 + 8);
        app.fast_forward_held = false;
        app.run_ticks(1, Instant::now());
        assert_eq!(app.host.tick_count, 2 + 8 + 1);
        let mut locked = rig("fast-forward-locked");
        locked.app.fast_forward_held = true;
        locked.app.run_ticks(3, Instant::now());
        assert_eq!(locked.app.host.tick_count, 3, "developer options locked");
    }

    #[test]
    fn the_pointer_takes_the_long_press_time_from_the_settings() {
        let mut rig = rig_with(
            "long-press",
            PlayerSettings {
                long_press_ms: 1200,
                ..PlayerSettings::default()
            },
        );
        assert_eq!(rig.app.pointer.long_press_ms(), 500);
        rig.app.run_ticks(1, Instant::now());
        assert_eq!(rig.app.pointer.long_press_ms(), 1200);
    }

    #[test]
    fn f2_opens_the_modal_and_the_modal_takes_the_presses() {
        let mut rig = rig("press");
        let app = &mut rig.app;
        // A press elsewhere is the game's, the corner where the gear sat included.
        assert!(!app.settings_press((10.0, 400.0), WINDOW));
        assert!(!app.settings_press((WINDOW.0 as f64 - 20.0, 20.0), WINDOW));
        assert!(!app.session.is_open());
        assert!(key(app, KeyCode::F2));
        assert!(app.session.is_open());
        // On the open modal every press in the window is taken; a tap on the backdrop closes it
        // once the button is up.
        app.cursor = Some((2.0, 2.0));
        assert!(app.settings_mouse(true, WINDOW));
        assert!(app.session.is_open());
        assert!(app.settings_mouse(false, WINDOW));
        assert!(!app.session.is_open());
    }

    #[test]
    fn return_to_launcher_ends_the_game_and_keeps_the_edits() {
        let mut rig = rig("return-to-launcher");
        let app = &mut rig.app;
        let (w, h) = WINDOW;
        assert!(key(app, KeyCode::F2));
        assert!(app.session.is_open());
        assert!(!app.host.should_exit);
        let (x, y) = app
            .session
            .modal_spot(w, h, wolf_host::ModalSpot::Return)
            .unwrap();
        app.cursor = Some((f64::from(x), f64::from(y)));
        assert!(app.settings_mouse(true, WINDOW));
        assert!(app.settings_mouse(false, WINDOW));
        assert!(!app.session.is_open());
        assert!(app.host.should_exit);
    }

    thread_local! {
        static DELIVERED: std::cell::RefCell<Vec<(String, bool)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    fn fake_copy(text: &str, report: bool) -> crate::diagnostics::CopyOutcome {
        DELIVERED.with(|log| log.borrow_mut().push((text.to_owned(), report)));
        crate::diagnostics::CopyOutcome::Copied
    }

    /// Presses the title row of the open panel from just left of the Close chip leftwards until
    /// a press is delivered; returns what it delivered.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn press_header_chip(app: &mut DesktopApp, report: bool) -> Option<String> {
        let (w, h) = WINDOW;
        let scale = wolf_host::slint_overlay::scale_for(w, h, 1.0);
        let y = ((h as f32 / scale - 900.0_f32.min(h as f32 / scale - 16.0)) / 2.0 + 28.0) * scale;
        let card = (w as f32 / scale - 16.0).min(760.0);
        let mut x = ((w as f32 / scale + card) / 2.0 - 14.0 - 56.0 - 10.0) * scale;
        while x > w as f32 / 2.0 {
            DELIVERED.with(|log| log.borrow_mut().clear());
            assert!(app.panel_press((f64::from(x), f64::from(y)), WINDOW));
            let sent = DELIVERED.with(|log| log.borrow().last().cloned());
            if let Some((text, which)) = sent
                && which == report
            {
                return Some(text);
            }
            x -= 3.0;
        }
        None
    }

    #[test]
    fn the_copy_and_report_chips_of_the_open_panel_deliver_and_show_the_outcome() {
        let mut rig = rig("panel-copy-chips");
        let app = &mut rig.app;
        app.copy_sink = fake_copy;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        serve_panel(app);
        compose_panel(app);
        let copied = press_header_chip(app, false).expect("the Copy chip delivered");
        assert!(!copied.is_empty());
        assert_eq!(app.session.take_hud_copy(), None, "served at once");
        let report = press_header_chip(app, true).expect("the Report chip delivered");
        assert!(report.starts_with("EASYWolf "), "{report}");
        assert_eq!(app.session.take_hud_copy(), None, "served at once");
        assert!(app.host.hud.is_open(), "the chips leave the panel open");
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn a_tick_serves_a_chip_press_that_was_still_pending() {
        let mut rig = rig("panel-copy-tick");
        let app = &mut rig.app;
        app.copy_sink = fake_copy;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        serve_panel(app);
        compose_panel(app);
        DELIVERED.with(|log| log.borrow_mut().clear());
        // A press kept by the panel but not yet synced (as a touch or a queued click leaves it).
        let (w, h) = WINDOW;
        let scale = wolf_host::slint_overlay::scale_for(w, h, 1.0);
        let y = ((h as f32 / scale - 900.0_f32.min(h as f32 / scale - 16.0)) / 2.0 + 28.0) * scale;
        let card = (w as f32 / scale - 16.0).min(760.0);
        let mut x = ((w as f32 / scale + card) / 2.0 - 14.0 - 56.0 - 10.0) * scale;
        while x > w as f32 / 2.0 {
            app.host.hud.handle_click(x as i32, y as i32, w, h);
            app.session.sync_host(&mut app.host, false);
            if app.session.take_hud_copy().is_some() {
                break;
            }
            x -= 3.0;
        }
        assert!(x > w as f32 / 2.0, "a chip was found");
        app.host.hud.handle_click(x as i32, y as i32, w, h);
        app.run_ticks(1, Instant::now());
        assert_eq!(DELIVERED.with(|log| log.borrow().len()), 1);
    }

    /// Draws the panel once and serves the press it kept, as the frames after a press do.
    fn compose_panel(app: &mut DesktopApp) {
        app.session.compose_with_host(
            WINDOW.0,
            WINDOW.1,
            &wolf_render::HudStats::default(),
            Some(&app.host),
        );
    }

    fn serve_panel(app: &mut DesktopApp) {
        app.session.sync_host(&mut app.host, false);
    }

    #[test]
    fn the_open_panel_takes_the_presses_and_a_backdrop_press_closes_it() {
        let mut rig = rig("panel-press");
        let app = &mut rig.app;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        compose_panel(app);
        // Inside the card: taken, still open.
        assert!(app.panel_press((640.0, 600.0), WINDOW));
        serve_panel(app);
        assert!(app.host.hud.is_open());
        // The backdrop: taken, closed by the next tick.
        assert!(app.panel_press((1.0, 1.0), WINDOW));
        serve_panel(app);
        assert!(!app.host.hud.is_open());
        // Closed: not the panel's.
        assert!(!app.panel_press((640.0, 360.0), WINDOW));
    }

    #[test]
    fn a_finger_that_began_on_the_panel_scrolls_it_and_never_reaches_the_game() {
        let mut rig = rig("panel-touch");
        let app = &mut rig.app;
        // Closed: nobody's finger.
        assert!(!app.panel_touch(1, TouchPhase::Started, (640.0, 400.0), WINDOW));

        app.host.hud.toggle(wolf_render::HudTab::Engine);
        assert!(app.panel_touch(2, TouchPhase::Started, (640.0, 400.0), WINDOW));
        assert_eq!(app.host.hud.scroll(), 0);
        // Dragging up by 20 pixels scrolls a line toward the end, and restarts from there.
        assert!(app.panel_touch(2, TouchPhase::Moved, (640.0, 380.0), WINDOW));
        assert_eq!(app.host.hud.scroll(), 1);
        assert!(app.panel_touch(2, TouchPhase::Moved, (640.0, 378.0), WINDOW));
        assert_eq!(app.host.hud.scroll(), 1, "a wobble from the new anchor");
        // Another finger is not this one's.
        assert!(!app.panel_touch(3, TouchPhase::Moved, (640.0, 300.0), WINDOW));
        assert!(app.panel_touch(2, TouchPhase::Ended, (640.0, 378.0), WINDOW));
        assert!(!app.panel_touch(2, TouchPhase::Ended, (640.0, 378.0), WINDOW));
    }

    #[test]
    fn a_finger_that_closed_the_panel_is_still_the_panels_until_it_lifts() {
        let mut rig = rig("panel-close-touch");
        let app = &mut rig.app;
        app.host.hud.toggle(wolf_render::HudTab::Engine);
        compose_panel(app);
        assert!(app.panel_touch(4, TouchPhase::Started, (2.0, 2.0), WINDOW));
        serve_panel(app);
        assert!(!app.host.hud.is_open(), "the backdrop closed it");
        assert!(app.panel_touch(4, TouchPhase::Moved, (30.0, 30.0), WINDOW));
        assert!(app.panel_touch(4, TouchPhase::Ended, (30.0, 30.0), WINDOW));
    }

    #[test]
    fn the_panel_keys_scroll_and_switch_tabs_only_while_it_is_open() {
        let mut rig = rig("panel-keys");
        let host = &mut rig.app.host;
        assert!(!host.hud_key(HudKey::TabNext), "closed: the game's");
        assert!(!host.hud_key(HudKey::ScrollDown));
        assert!(host.hud_key(HudKey::Engine));
        assert!(host.hud_key(HudKey::ScrollDown));
        assert_eq!(host.hud.scroll(), 1);
        assert!(host.hud_key(HudKey::ScrollUp));
        assert_eq!(host.hud.scroll(), 0);
        assert!(host.hud_key(HudKey::TabNext));
        assert_eq!(host.hud.tab(), wolf_render::HudTab::Pictures);
    }

    #[test]
    fn a_touch_that_began_on_the_modal_stays_with_it() {
        let mut rig = rig("touch");
        let app = &mut rig.app;
        // The modal is closed: the game's finger.
        assert!(!app.settings_touch(1, TouchPhase::Started, (10.0, 400.0), WINDOW));
        assert!(!app.settings_touch(1, TouchPhase::Ended, (10.0, 400.0), WINDOW));

        assert!(key(app, KeyCode::F2));
        let on_modal = (640.0, 360.0);
        assert!(app.settings_touch(2, TouchPhase::Started, on_modal, WINDOW));
        assert!(app.session.is_open());
        assert_eq!(app.modal_touches, vec![2]);
        assert!(app.settings_touch(2, TouchPhase::Moved, (640.0, 360.0), WINDOW));
        assert!(app.settings_touch(2, TouchPhase::Ended, (640.0, 360.0), WINDOW));
        assert!(app.modal_touches.is_empty());
        // A finger the modal never saw begin is not its to end.
        assert!(!app.settings_touch(3, TouchPhase::Ended, (640.0, 360.0), WINDOW));
    }

    #[test]
    fn a_slider_dragged_with_the_mouse_saves_once_when_it_is_let_go() {
        let mut rig = rig("drag");
        open_tab(&mut rig.app, SettingsTab::Controls);
        let app = &mut rig.app;
        assert!(!rig.path.exists());
        let (w, h) = WINDOW;
        let (left, y) = app
            .session
            .modal_spot(w, h, wolf_host::ModalSpot::OpacityLeft)
            .unwrap();
        let (right, _) = app
            .session
            .modal_spot(w, h, wolf_host::ModalSpot::OpacityRight)
            .unwrap();
        // The button goes down on the pad opacity slider and is dragged to its far end.
        app.cursor = Some((f64::from(left), f64::from(y)));
        assert!(app.settings_mouse(true, WINDOW));
        // The page scrolls, and a scrolling page holds a press back for a moment (to tell a drag of
        // the page from a touch of a control) before it reaches the slider.
        std::thread::sleep(std::time::Duration::from_millis(150));
        app.session
            .compose(WINDOW.0, WINDOW.1, &wolf_render::HudStats::default());
        for x in (left..=right).step_by(4) {
            app.settings_drag((f64::from(x), f64::from(y)), WINDOW);
        }
        assert!(app.session.has_unsaved(), "the drag edited a setting");
        assert!(
            !rig.path.exists(),
            "nothing is written while the button is held"
        );
        app.cursor = Some((f64::from(right), f64::from(y)));
        assert!(
            app.settings_mouse(false, WINDOW),
            "the release belongs to the modal"
        );
        assert!(rig.path.is_file());
        assert!(!app.session.has_unsaved());
    }
}
