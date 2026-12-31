//! winit application: window, fixed 60 Hz tick loop, and presentation through
//! wgpu or, as a fallback, softbuffer.

use std::borrow::Cow;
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
use wolf_host::native_audio::UiVoice;
use wolf_host::pacing::DisplayFacts;
use wolf_host::precise_wait::SystemWaitClock;
use wolf_host::vsync_steps::VsyncSteps;
use wolf_host::{
    EngineHost, EntryKey, HudMode, MappedPoint, OverlayLayer, PointerInput, VsyncMode,
    composite_onto,
};
use wolf_host_ui::{PlayPanelKind, SettingsSession};
use wolf_render::FrameBuffer;
use wolf_render::{HudKey, PacingHud};

use crate::input_map::{
    InputMap, NoClipChord, SystemKey, hud_key, is_debug_pause_key, is_fast_forward_key,
    is_frame_step_key, panel_key, system_key,
};
use crate::library_window;
use crate::options::{PacingOptions, RendererChoice, TimerMode};
use crate::pacing_session::{PacingSession, PresentTiming};
use crate::pointer_map::{Geometry, button_bit, view_rect};
use crate::settings_keys::{is_toggle_key, nav_key, repeats};
use crate::tick_source::{
    TickChoice, TimerTicks, VsyncWatchdog, choose_tick_source, describe_monitor,
    describe_tick_source, prefers_mailbox,
};
use crate::timer::TimerResolution;
use crate::wgpu_presenter::{self, PresenterSettings, ScaleLook, WgpuPresenter};
use crate::window_scale::keep_size_across_scale_change;
use wolf_host::pack_config::DesktopWindowConfig;
use wolf_host::preferences::SettingsStore;
use wolf_host::scaler::{blit_framebuffer_integer, from_surface_pixel, to_surface_pixel};
use wolf_host::winit_keys::entry_key;

mod debug_tools;
mod input;
mod present_gate;
mod redraw;
#[cfg(test)]
mod repeated_frame_tests;
mod rest;
mod startup;

/// How long `--tick-source auto` spins before a tick's deadline on a sharpened timer.
const AUTO_SPIN: Duration = Duration::from_millis(1);

/// The refresh rate of the monitor `window` is on, in millihertz, where it reports one.
fn refresh_rate(window: &Window) -> Option<u32> {
    window
        .current_monitor()
        .and_then(|monitor| monitor.refresh_rate_millihertz())
        .filter(|&mhz| mhz > 0)
}

/// Whether frames come at the display's pace: a present mode that waits for it, on a window
/// that is showing (nothing paces the redraws of a minimized one).
fn frames_are_paced(presenter: &PresenterBackend) -> bool {
    let window = presenter.window();
    let minimized = || {
        let size = window.inner_size();
        size.width == 0 || size.height == 0 || window.is_minimized() == Some(true)
    };
    presenter.waits_for_display() && !minimized()
}

type Surface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

/// Presents through softbuffer: the CPU scales each frame into the window.
struct SoftbufferPresenter {
    // Field order is drop order: the surface goes before its context and window.
    surface: Surface,
    _context: softbuffer::Context<Arc<Window>>,
    window: Arc<Window>,
    size: PhysicalSize<u32>,
}

/// Puts what a window of `size` shows into `buffer`: the game's `frame` scaled into it, with the
/// overlay `layer` over it.
fn compose_window(
    buffer: &mut [u32],
    size: PhysicalSize<u32>,
    frame: &FrameBuffer,
    layer: &OverlayLayer,
) {
    blit_framebuffer_integer(frame, buffer, size.width, size.height);
    composite_onto(
        layer,
        buffer,
        size.width,
        size.height,
        from_surface_pixel,
        to_surface_pixel,
    );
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
        compose_window(&mut buffer, self.size, host.shown_frame(), layer);
        // Lets winit request a frame callback, so RedrawRequested follows the
        // compositor's pace. Without it, Wayland stops releasing buffers and
        // softbuffer blocks in buffer_mut(), freezing the event loop.
        self.window.pre_present_notify();
        if let Err(e) = buffer.present() {
            eprintln!("Failed to present frame: {e}");
            return PresentTiming::default();
        }
        PresentTiming {
            suboptimal: false,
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
    /// Opens the backend `--renderer` (or `EASYWOLF_RENDERER`) asks for on `window`.
    fn new(
        window: Arc<Window>,
        renderer: RendererChoice,
        settings: PresenterSettings,
    ) -> Result<Self, String> {
        let chosen = select_renderer(
            renderer,
            || WgpuPresenter::new(window.clone(), settings).map_err(|e| e.to_string()),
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

    /// The hardware scene rasterizer on this backend's GPU, for the host to draw its frames with
    ///; `None` on the CPU path, which keeps the software rasterizer.
    fn scene_renderer(&self) -> Option<wolf_render::gpu::GpuRenderer> {
        match self {
            Self::Wgpu(presenter) => Some(presenter.scene_renderer()),
            Self::Softbuffer(_) => None,
        }
    }

    /// Keeps the pipelines the GPU compiled for a later run
    /// ([`WgpuPresenter::save_pipeline_cache`]).
    fn save_pipeline_cache(&mut self) {
        if let Self::Wgpu(presenter) = self {
            presenter.save_pipeline_cache();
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

    /// The size in window pixels a frame laid out as `logical_scene` is shown at, which the
    /// scene renderer can draw at; `None` on the CPU path.
    fn target_display_size(&self, logical_scene: (u32, u32)) -> Option<(u32, u32)> {
        match self {
            Self::Wgpu(presenter) => Some(presenter.target_display_size(logical_scene)),
            Self::Softbuffer(_) => None,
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

/// Whether the window's own key `key` works under the pack's `window` table: with
/// `allow_fullscreen_toggle = false` neither `F11` (full screen) nor `F4` (the window scale) does.
fn system_key_allowed(window: DesktopWindowConfig, key: SystemKey) -> bool {
    match key {
        SystemKey::ToggleFullscreen | SystemKey::ChangeScreenSize => window.allow_fullscreen_toggle,
        SystemKey::ReturnToTitle => true,
    }
}

/// The game window's attributes: titled `title`, `size` large, with `icon`, and started as the
/// pack's `window` table says (borderless full screen, resizable or not).
fn window_attributes(
    title: &str,
    size: LogicalSize<u32>,
    icon: Option<Icon>,
    window: DesktopWindowConfig,
) -> WindowAttributes {
    let mut attributes = WindowAttributes::default()
        .with_title(title)
        .with_inner_size(size)
        .with_decorations(true)
        .with_resizable(window.resizable);
    if window.fullscreen {
        attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
    }
    if icon.is_some() {
        attributes = attributes.with_window_icon(icon);
    }
    attributes
}

/// The desktop host: forwards keyboard input to the engine, ticks it at a fixed
/// rate, and presents each new frame scaled to the window.
pub struct DesktopApp {
    host: EngineHost,
    /// Where the HUD's Copy and Report chips deliver their text (the clipboard, or a file); a
    /// test swaps it so nothing leaves the process.
    copy_sink: fn(&str, bool) -> crate::diagnostics::CopyOutcome,
    input_map: InputMap,
    /// The physical gamepads, read once a frame.
    pads: crate::gamepad::PadState,
    /// Plays the sounds of the settings modal on the game's own output ([`Self::set_ui_voice`]);
    /// `None` without a device.
    ui_voice: Option<UiVoice>,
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
    /// The window's focus and close requests under the pack's `[runtime]` table.
    runtime: crate::runtime::WindowRuntime,
    /// The window size as a multiple of the logical resolution: the opening one, then `F4`'s.
    scale: u32,
    timestep: TimerTicks,
    /// The game's frame rate.
    fps: u32,
    /// The frame-locked schedule, when `--tick-source auto` or `vsync` locked to the
    /// display: ticks run on presented frames and `timestep` is idle. `None`: the timer
    /// schedules ticks.
    vsync: Option<VsyncSteps>,
    /// Whether frames came at the display's pace when the tick source was last settled.
    frames_paced: bool,
    /// The window moved or changed size since, so it may be on a display of another rate.
    window_moved: bool,
    /// The timer resolution `--tick-source auto` raised while its ticks are on the timer.
    auto_timer: Option<TimerResolution>,
    /// Watches the frame-locked ticks `--tick-source auto` chose.
    vsync_watchdog: VsyncWatchdog,
    /// The file to make once the first picture is up, for the library that waits for it.
    ready_file: Option<std::path::PathBuf>,
    /// Keeps the ticks off the display while nothing moves.
    still: rest::StillWatch,
    /// The ticks run since `still` last looked.
    ticks_run: u32,
    /// The watchdog found that presenting does not wait, whatever the present mode says.
    display_unpaced: bool,
    /// The time between two refreshes of the window's monitor.
    display_interval: Duration,
    /// When the next frame between ticks is due, where the present does not pace them.
    next_display_frame: Option<Instant>,
    /// When the game's frame was last drawn; `None` before the first and while it stands still.
    last_render: Option<Instant>,
    /// What the output stream reports, for the HUD; `None` without a low-latency stream.
    audio_probe: Option<crate::audio::AudioProbe>,
    /// Where the probe and the UI voice arrive once the audio device, opening on a background
    /// thread, is there; `None` once taken (or when the caller gave them directly).
    audio_links: Option<crate::audio::OutputLinks>,
    /// The start-up work left for the idle moments after the first frame.
    after_first_frame: startup::AfterFirstFrame,
    present_gate: present_gate::PresentGate,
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
    /// The file of the game's own settings, when it has one ([`Preferences::game_file`]).
    game_file: Option<std::path::PathBuf>,
    /// The no-clip chord (`Alt+Ctrl`): while held, no-clip besides the developer setting.
    no_clip_chord: NoClipChord,
    /// A developer fast-forward key (`F5`, backquote) is held.
    fast_forward_held: bool,
    /// The developer pause (`F6`): no tick runs but the ones [`Self::pending_frame_steps`] asks.
    debug_paused: bool,
    /// The single ticks the frame-step key (`.`) asked for while paused, not yet run.
    pending_frame_steps: u32,
    /// A Shift key is held: `F6` and `F7` are then the savestate keys.
    shift_held: bool,
    /// The command line asked for a debugging session (`--load-state`, `--paused`): the
    /// developer keys work without Developer Mode.
    launch_debug: bool,
    /// The note the window title shows after the game's title ("[STATE SAVED]"), and until when.
    title_flash: Option<(Cow<'static, str>, Instant)>,
    /// Where the savestates and bug bundles are written and read.
    debug_io: debug_tools::DebugIo,
    /// The left button went down on the modal and has not come up: moves drag its sliders.
    modal_mouse: bool,
    /// The fingers whose touch began on the modal.
    modal_touches: Vec<u64>,
    /// A finger has touched the window: the quick bar island shows from then on (a keyboard has
    /// Ctrl and Shift of its own, so a window driven by the mouse and the keys is kept clear).
    touch_seen: bool,
    /// The fingers whose touch began on the quick bar island: it owns them until they lift.
    quick_touches: Vec<u64>,
    /// The left button went down on the quick bar island and has not come up.
    quick_mouse: bool,
    /// Without a touch, when the island's handle goes away again: set while a mouse pointer
    /// moves near the top of the window.
    quick_reveal: Option<Instant>,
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
    /// The file of this game's own settings, which the player's edits go to when it has one.
    pub game_file: Option<std::path::PathBuf>,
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
        let Preferences {
            mut session,
            store,
            game_file,
        } = preferences;
        host.interactive_text_input = true;
        // A frame identical to the one on screen is not presented again ([`present_gate`]).
        host.set_repeated_frames_detected(!crate::options::presents_every_frame());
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
        let runtime = crate::runtime::WindowRuntime::new(session.policy().runtime_behavior());
        let title_shown = crate::manifest::window_title(session.policy(), &title, None);
        let pacing = PacingSession::new(started, options.pacing_log.as_deref());
        Self {
            host,
            input_map: InputMap::new(),
            // Opened once the first frame is on screen ([`startup`]).
            pads: crate::gamepad::PadState::unopened(),
            ui_voice: None,
            pointer: PointerInput::new(),
            cursor: None,
            title_shown,
            title,
            icon,
            runtime,
            scale: scale.max(1),
            timestep: TimerTicks::new(fps, Instant::now(), options.spin()),
            fps,
            vsync: None,
            frames_paced: false,
            window_moved: false,
            auto_timer: None,
            vsync_watchdog: VsyncWatchdog::default(),
            // A game started from the library is told which file says that it is up.
            ready_file: std::env::var_os(crate::ready::READY_FILE).map(Into::into),
            still: rest::StillWatch::default(),
            ticks_run: 0,
            display_unpaced: false,
            display_interval: redraw::display_interval(None),
            next_display_frame: None,
            last_render: None,
            audio_probe: None,
            audio_links: None,
            after_first_frame: startup::AfterFirstFrame::default(),
            present_gate: present_gate::PresentGate::default(),
            frozen_at: None,
            has_stepped: false,
            options,
            started,
            presenter: None,
            pacing,
            timer_note,
            session,
            store,
            game_file,
            no_clip_chord: NoClipChord::default(),
            fast_forward_held: false,
            debug_paused: false,
            pending_frame_steps: 0,
            shift_held: false,
            launch_debug: false,
            title_flash: None,
            debug_io: debug_tools::DebugIo::DISK,
            modal_mouse: false,
            modal_touches: Vec::new(),
            touch_seen: false,
            quick_touches: Vec::new(),
            quick_mouse: false,
            quick_reveal: None,
            panel_mouse: None,
            panel_touch: None,
            copy_sink: crate::diagnostics::copy_text,
        }
    }
}

impl DesktopApp {
    /// Applies the developer keys of `event`: `Alt+Ctrl` held is no-clip (the
    /// game sees both keys too), and the HUD's keys open, close and page the
    /// overlay. True when the HUD took the key, so the game must not see it.
    fn hud_input(&mut self, event: &KeyEvent) -> bool {
        let PhysicalKey::Code(code) = event.physical_key else {
            return false;
        };
        if self.no_clip_chord.key(code, event.state.is_pressed()) {
            self.session
                .sync_host(&mut self.host, self.no_clip_chord.held());
            return false;
        }
        if is_fast_forward_key(code) {
            self.fast_forward_held = event.state.is_pressed();
            return false;
        }
        if self.debug_tool_input(code, event.state.is_pressed(), event.repeat)
            || self.debug_key(code, event.state.is_pressed(), event.repeat)
        {
            return true;
        }
        let Some(key) = hud_key(code) else {
            return false;
        };
        event.state.is_pressed() && self.hud_press(key, event.repeat)
    }

    /// A press of the HUD's key `key` (`repeat`: the OS's typematic repeat of it). True when the
    /// HUD took it. A pack with no Developer HUD has no key to open it: the press is the game's.
    fn hud_press(&mut self, key: HudKey, repeat: bool) -> bool {
        if key == HudKey::Engine && !self.host.hud.is_open() && !self.session.hud_allowed() {
            return false;
        }
        // Holding an arrow pages or scrolls on; the other keys act once per press.
        let paging = matches!(
            key,
            HudKey::PageNext | HudKey::PagePrevious | HudKey::ScrollUp | HudKey::ScrollDown
        );
        if repeat && !paging {
            return key != HudKey::Close || self.host.hud.is_open();
        }
        self.host.hud_key(key)
    }

    /// The developer pause (`F6`) and frame-step (`.`) keys, while the developer options are
    /// unlocked; true when the key was one of them, so the game must not see it. `F6` toggles
    /// the pause once per press; `.` asks for one more tick while paused, and its typematic
    /// repeat steps on while held. The panel open, `.` is left alone.
    fn debug_key(&mut self, code: KeyCode, pressed: bool, repeat: bool) -> bool {
        if !self.debug_keys_unlocked() {
            return false;
        }
        if is_debug_pause_key(code) {
            if pressed && !repeat {
                self.debug_paused = !self.debug_paused;
                if !self.debug_paused {
                    self.pending_frame_steps = 0;
                }
                self.update_title();
                self.request_redraw();
            }
            return true;
        }
        if is_frame_step_key(code) && self.debug_paused && !self.host.hud.is_open() {
            if pressed {
                self.pending_frame_steps = self.pending_frame_steps.saturating_add(1);
                self.request_redraw();
            }
            return true;
        }
        false
    }

    /// Applies a player's function key: `F11` maximizes the game screen (a
    /// borderless full screen) or restores it, `F12` sends the game back to
    /// its title screen (system variable 120 reads 1 after it).
    fn system_key(&mut self, key: SystemKey) {
        if !system_key_allowed(self.session.policy().window(), key) {
            return;
        }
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
        library_window::shrink_to_screen(&window, size.to_physical(window.scale_factor()));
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
        let refresh = refresh_rate(presenter.window());
        let choice = choose_tick_source(
            self.options.tick_source,
            frames_are_paced(presenter) && !self.display_unpaced,
            refresh,
            self.fps,
        );
        (refresh, choice)
    }

    /// Runs the ticks as `vsync` says from now on. When `auto` leaves them to the timer, the
    /// timer is sharpened; when they count frames, it is left alone.
    fn pace_ticks(&mut self, vsync: Option<VsyncSteps>) {
        self.vsync = vsync;
        self.still.parked = None;
        self.vsync_watchdog.reset();
        if self.options.auto_sharpens_timer() {
            let on_timer = self.vsync.is_none();
            self.auto_timer = on_timer.then(|| TimerResolution::raise(TimerMode::Precise));
            self.timestep
                .set_spin(if on_timer { AUTO_SPIN } else { Duration::ZERO });
            self.timer_note = self.auto_timer.as_ref().map_or_else(
                || "not raised (ticks follow presented frames)".to_owned(),
                |timer| timer.describe(TimerMode::Precise),
            );
        }
        self.timestep.reset(Instant::now());
    }

    /// Settles the tick source again when what it rests on changes: presenting starts or
    /// stops waiting for the display (the vsync setting, a minimized window), or the window
    /// reaches a display of another rate. A stale frame lock would freeze the game or run it
    /// at the wrong speed.
    fn follow_presenter_pacing(&mut self) {
        let Some(presenter) = &self.presenter else {
            return;
        };
        let paced = frames_are_paced(presenter);
        if paced == self.frames_paced && !self.window_moved {
            return;
        }
        let interval = redraw::display_interval(refresh_rate(presenter.window()));
        // Another present mode or another display may wait where the last one did not.
        if paced != self.frames_paced || interval != self.display_interval {
            self.display_unpaced = false;
        }
        self.display_interval = interval;
        self.frames_paced = paced;
        self.window_moved = false;
        self.vsync_watchdog.reset();
        let (refresh, choice) = self.choose_ticks(presenter);
        let per_tick = |steps: &Option<VsyncSteps>| steps.map(|steps| steps.frames_per_tick());
        if per_tick(&choice.vsync) == per_tick(&self.vsync.or(self.still.parked)) {
            return;
        }
        if let Some(notice) = &choice.notice {
            eprintln!("notice: {notice}");
        }
        // Frame-locked ticks only run from redraws, so the first one has to be asked for.
        if choice.vsync.is_some() {
            presenter.window().request_redraw();
        }
        self.pace_ticks(choice.vsync);
        self.update_pacing_facts(refresh, &choice);
    }

    /// Records in the pacing figures what now schedules the ticks.
    fn update_pacing_facts(&mut self, refresh_millihertz: Option<u32>, choice: &TickChoice) {
        if let Some(presenter) = &self.presenter {
            let facts = self.display_facts(presenter, refresh_millihertz, choice);
            self.pacing.set_facts(facts);
        }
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
        let aspect = self.extend_aspect();
        self.host.set_extend_aspect(aspect);
    }

    /// The window's shape, when "Extend Map" is on and the window has a size.
    fn extend_aspect(&self) -> Option<f32> {
        self.session
            .settings()
            .extend_map
            .then(|| self.window_size())
            .flatten()
            .filter(|&(w, h)| w > 0 && h > 0)
            .map(|(w, h)| w as f32 / h as f32)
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
        let mut wanted = crate::manifest::window_title(
            self.session.policy(),
            &self.title,
            self.host.title_bar(),
        );
        if self.debug_paused {
            wanted.push_str(" [PAUSED]");
        }
        if let Some((note, _)) = &self.title_flash {
            wanted.push(' ');
            wanted.push_str(note);
        }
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
        self.session.quick_bar_release_all();
    }

    /// Tells the session the time: what a new moment is stamped with.
    fn stamp_moment_time(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            });
        self.session
            .set_moment_time(now, crate::engine::local_utc_offset_now());
    }

    /// Shows the quick bar island once a finger has touched the window, and before that while
    /// a mouse has called for it ([`Self::quick_bar_reveal`]) or it is open; never while the
    /// game asks for text (the input box has the keys then). Hiding it lets go of its keys.
    fn sync_quick_bar(&mut self) {
        let called = self.touch_seen
            || self.quick_reveal.is_some()
            || self.session.quick_bar().is_expanded();
        let shown = called && self.host.text_entry.is_none();
        self.session.set_quick_bar_visible(shown);
    }

    /// What has to follow a change the player made in the modal, or its opening or closing:
    /// the host takes the settings, the file is written, and a closed modal hands back the
    /// keys. `was_open` is whether the modal was open before the input.
    fn settings_touched(&mut self, was_open: bool) {
        let is_open = self.session.freezes_game();
        if is_open && !was_open {
            self.release_game_input();
        }
        self.stamp_moment_time();
        self.session
            .sync_host(&mut self.host, self.no_clip_chord.held());
        // Dragging a slider saves once, when the button or finger comes up; a closed modal saves
        // whatever is left.
        let held = self.modal_mouse || !self.modal_touches.is_empty();
        if self.session.take_save(held && is_open) {
            self.save_settings();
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
                self.save_settings();
            }
            self.host.should_exit = true;
        }
        if let Some(presenter) = &self.presenter {
            presenter.window().request_redraw();
        }
    }

    /// Writes the settings: to the game's own file when it has one, as what differs from the
    /// player's, else to the player's file.
    fn save_settings(&mut self) {
        let Some(file) = &self.game_file else {
            self.store.save(self.session.settings());
            return;
        };
        if let Some(system) = self
            .store
            .load()
            .taking_menu_language(self.session.settings())
        {
            self.store.save(&system);
        }
        if let Err(error) = self
            .session
            .settings()
            .save_override(&self.store.load(), file)
        {
            log::warn!("cannot save {}: {error}", file.display());
        }
    }

    /// The Developer HUD's Copy and Report chips: the clipboard, or a file beside the logs; the
    /// Bundle chip saves a bug bundle as `F10` does. The chip then shows the outcome. True when
    /// a request was served.
    fn drain_hud_copy(&mut self) -> bool {
        let Some(clip) = self.session.take_hud_copy() else {
            return false;
        };
        if clip.copy == wolf_host_ui::slint_hud::HudCopy::Bundle {
            let note = if self.save_bug_bundle().is_ok() {
                "Saved"
            } else {
                "Failed"
            };
            self.session.set_hud_copy_status(clip.copy, note);
            self.request_redraw();
            return true;
        }
        let outcome = (self.copy_sink)(
            &clip.text,
            clip.copy == wolf_host_ui::slint_hud::HudCopy::Report,
        );
        self.session.set_hud_copy_status(clip.copy, outcome.note());
        if let Some(presenter) = &self.presenter {
            presenter.window().request_redraw();
        }
        true
    }
}

impl ApplicationHandler for DesktopApp {
    /// The window and its GPU surface go while the event loop still holds
    /// the display connection: dropped after it (with the app, once
    /// `run_app` returns), the surface talks to a closed connection.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if self.session.has_unsaved() {
            self.save_settings();
        }
        // Dropping the presenter waits for the cache file to be written.
        if let Some(presenter) = &mut self.presenter {
            presenter.save_pipeline_cache();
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
        let attributes = window_attributes(
            &self.title_shown,
            size,
            self.icon.clone(),
            self.session.policy().window(),
        );
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                eprintln!("Failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        if window.fullscreen().is_none() {
            library_window::shrink_to_screen(&window, size.to_physical(window.scale_factor()));
        }
        // The player's look and vsync from the start: the swapchain is configured once, not with
        // the defaults first and again on the first frame.
        let settings = PresenterSettings {
            look: ScaleLook::of(&self.options, self.session.settings()),
            vsync: Some(self.session.settings().vsync_mode),
            prefer_mailbox: prefers_mailbox(
                self.options.tick_source,
                Some(self.session.settings().vsync_mode),
                refresh_rate(&window),
                self.fps,
            ),
            ..PresenterSettings::from(&self.options)
        };
        match PresenterBackend::new(window, self.options.renderer, settings) {
            Ok(presenter) => {
                let (refresh, choice) = self.choose_ticks(&presenter);
                if let Some(notice) = &choice.notice {
                    eprintln!("notice: {notice}");
                }
                self.frames_paced = frames_are_paced(&presenter);
                self.display_interval = redraw::display_interval(refresh);
                self.pace_ticks(choice.vsync);
                let facts = self.display_facts(&presenter, refresh, &choice);
                println!("  Display:");
                for (label, value) in &facts.entries {
                    println!("    {label}: {value}");
                }
                self.pacing.set_facts(facts);
                // The wgpu presenter draws the frames with the scene renderer on its device; the
                // softbuffer one keeps the CPU rasterizer.
                match presenter.scene_renderer() {
                    Some(renderer) => {
                        println!("  Scene: wgpu (hardware scene rasterizer, CPU fallback)");
                        self.host.attach_gpu_renderer(renderer);
                    }
                    None => drop(self.host.detach_gpu_renderer()),
                }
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
        if matches!(
            event,
            WindowEvent::Moved(_)
                | WindowEvent::Resized(_)
                | WindowEvent::ScaleFactorChanged { .. }
        ) {
            self.window_moved = true;
        }
        match event {
            WindowEvent::CloseRequested => self.on_close_requested(event_loop),
            WindowEvent::ThemeChanged(theme) => {
                self.set_system_theme(Some(theme));
                self.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } => self.on_keyboard(&event),
            WindowEvent::ModifiersChanged(modifiers) => {
                self.shift_held = modifiers.state().shift_key();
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
                self.on_cursor_moved((position.x, position.y));
            }
            WindowEvent::MouseInput { state, button, .. } => self.on_mouse_input(state, button),
            WindowEvent::CursorLeft { .. } => self.on_cursor_left(),
            WindowEvent::MouseWheel { delta, .. } => self.on_mouse_wheel(delta),
            WindowEvent::Touch(touch) => self.on_touch(&touch),
            WindowEvent::Focused(focused) => {
                if focused {
                    self.present_gate.force_present();
                }
                self.on_focused(focused);
            }
            WindowEvent::Occluded(false) => {
                self.present_gate.force_present();
                self.request_redraw();
            }
            WindowEvent::Resized(size) => {
                self.present_gate.force_present();
                if let Some(presenter) = &mut self.presenter {
                    presenter.resize(size);
                    presenter.window().request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } => {
                self.present_gate.force_present();
                if let Some(presenter) = &self.presenter {
                    keep_size_across_scale_change(
                        event_loop,
                        presenter.window().inner_size(),
                        &mut inner_size_writer,
                    );
                }
            }
            WindowEvent::RedrawRequested => self.on_redraw(),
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
        self.follow_presenter_pacing();
        let mut ran_ticks = false;
        let wake = if self.vsync.is_some() {
            None
        } else {
            let due = self.timestep.next_tick();
            let (ticks, wake) = self.timestep.due(Instant::now(), &SystemWaitClock);
            ran_ticks = ticks > 0;
            if ticks > 0 {
                self.run_ticks(ticks, due);
                if let Some(presenter) = &self.presenter {
                    self.present_gate.tick_redraw_requested();
                    presenter.window().request_redraw();
                }
            }
            Some(wake)
        };
        let wake = self.pace_display_frames(wake, ran_ticks);
        let hide = self.expire_quick_reveal(Instant::now());
        let wake = match (wake, hide) {
            (Some(wake), Some(hide)) => Some(wake.min(hide)),
            (wake, hide) => wake.or(hide),
        };
        if self.host.should_exit {
            event_loop.exit();
            return;
        }
        self.expire_title_flash();
        // An idle moment: no tick ran, so no frame is waiting to be drawn (with frame-locked
        // ticks, the redraws come from the display and this runs between them).
        if self.vsync.is_some() || !ran_ticks {
            self.after_first_frame_step();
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
                self.timestep.spin().as_millis()
            ),
        );
        facts.push(
            "tick source",
            describe_tick_source(self.options.tick_source, choice),
        );
        if let Some(path) = self.pacing.log_path() {
            facts.push("pacing log", path.display().to_string());
        }
        facts
    }

    /// Plays the cues of the settings modal (a tick, a latch, a thud) on `voice` from now on: the
    /// voice of the game's own audio output ([`crate::audio::DesktopAudio::ui_voice`]).
    /// Why the engine stopped the game on its own, if it did ([`EngineHost::halted_by`]).
    pub(crate) fn halted_by(&self) -> Option<wolf_host::Refusal> {
        self.host.halted_by()
    }

    pub fn set_ui_voice(&mut self, voice: Option<UiVoice>) {
        self.ui_voice = voice;
    }

    /// Reads the output stream's figures for the HUD from `probe` from now on.
    pub fn set_audio_probe(&mut self, probe: Option<crate::audio::AudioProbe>) {
        self.audio_probe = probe;
    }

    /// Takes the audio probe and the UI voice from `links` once the audio device, opening on a
    /// background thread, is there ([`crate::audio::DesktopAudio::links`]).
    pub fn set_audio_links(&mut self, links: crate::audio::OutputLinks) {
        self.audio_links = Some(links);
        self.take_audio_links();
    }

    /// Runs one tick when none has run yet, so the first frame drawn is the one after the first
    /// `Update()` and not the bare initial map (a one-frame flash of Map 0 before the title).
    fn ensure_first_tick(&mut self) {
        if !self.has_stepped {
            // `--paused` stops on the first frame drawn, which is after that tick.
            let paused = std::mem::take(&mut self.debug_paused);
            self.run_ticks(1, Instant::now());
            self.debug_paused = paused;
        }
    }

    /// Whether the developer pause holds this frame's ticks back: paused with no frame step
    /// asked for. A step asked for is taken here, so the frame runs it.
    fn holds_debug_pause(&mut self) -> bool {
        if !self.debug_paused {
            return false;
        }
        if self.pending_frame_steps == 0 {
            return true;
        }
        self.pending_frame_steps -= 1;
        false
    }

    /// Simulates `ticks` ticks with the input the window has seen so far; the first
    /// was scheduled for `first_due`.
    fn run_ticks(&mut self, ticks: u32, first_due: Instant) {
        self.ticks_run = self.ticks_run.saturating_add(ticks);
        // The modal holds the game still: no tick, so neither the event VM nor a timer advances.
        // The ticks that were due are dropped, not caught up on after it closes.
        // So does a window out of focus under `pause_on_unfocus`.
        if ticks == 0 || self.session.freezes_game() || self.runtime.paused() {
            return;
        }
        // The F1 panel holds the game still too (a cutscene video must not run out behind it), but
        // still serves its own presses, which is how a backdrop press closes it.
        if self.host.hud.is_open() || self.holds_debug_pause() {
            self.session
                .sync_host(&mut self.host, self.no_clip_chord.held());
            self.drain_hud_copy();
            return;
        }
        self.session
            .sync_host(&mut self.host, self.no_clip_chord.held());
        self.pointer.set_long_press_ms(self.host.long_press_ms);
        self.pointer.set_swipe_step_mm(self.host.swipe_step_mm);
        self.pointer
            .set_two_finger_cancel(self.host.two_finger_cancel);
        self.pointer
            .set_touch_conversion(self.host.touch_conversion());
        let typing = self.host.text_entry.is_some();
        // A finger resting on the game turns into a right click.
        self.pointer.advance(self.timestep.elapsed(ticks));
        let keys = InputSnapshot {
            mouse: self.pointer.mouse(),
            // Taps made and released since the last tick still count for this one.
            ..self
                .input_map
                .sample_with_rules(self.session.policy().controls())
        };
        // A key is held while the keyboard, a gamepad or the quick bar island holds it.
        let mut input = wolf_host::gamepad::either(keys, self.pads.held());
        self.session.add_quick_bar_input(&mut input);
        self.host.input = input;
        self.has_stepped = true;
        let began = Instant::now();
        // The developer fast-forward runs several ticks for each one that is due; a frame step
        // of the developer pause runs exactly one.
        let simulated = if self.debug_paused {
            1
        } else {
            ticks.saturating_mul(self.session.tick_multiplier(self.fast_forward_held))
        };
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
            self.sync_quick_bar();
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
mod runtime_tests;

#[cfg(test)]
mod ui_cue_tests;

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
    use wolf_host::{AssetLoader, PlayerSettings};
    use wolf_host_ui::SettingsTab;

    pub(super) struct Rig {
        pub(super) app: DesktopApp,
        audio: RecordingAudio,
        path: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.path.parent().unwrap());
        }
    }

    pub(super) fn rig_with(tag: &str, settings: PlayerSettings) -> Rig {
        rig_with_policy(
            tag,
            settings,
            wolf_host::pack_config::SettingsPolicy::unpackaged(
                wolf_host::pack_config::TargetPlatform::Desktop,
            ),
        )
    }

    /// [`rig_with`] for a game whose pack has `policy`.
    pub(super) fn rig_with_policy(
        tag: &str,
        settings: PlayerSettings,
        policy: wolf_host::pack_config::SettingsPolicy,
    ) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "easywolf-app-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("easywolf").join("settings.ini");
        let store = SettingsStore::new(path.clone());
        let mut session = SettingsSession::with_policy(settings, policy);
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
            Preferences {
                session,
                store,
                game_file: None,
            },
        );
        let mut app = app;
        // A test writes no savestate or bundle to disk; the tool tests put memory in its place.
        app.debug_io = debug_tools::DebugIo {
            write: |_, _| Err("tests write no files".to_owned()),
            read: |_| Err("tests read no files".to_owned()),
            clip: |_| Ok(()),
        };
        Rig { app, audio, path }
    }

    pub(super) fn rig(tag: &str) -> Rig {
        rig_with(tag, PlayerSettings::default())
    }

    #[test]
    fn a_game_with_its_own_settings_keeps_the_edits_in_its_file() {
        let mut rig = rig("own-file");
        let file = rig.path.with_file_name("alpha.ini");
        rig.app.game_file = Some(file.clone());
        rig.app.session.adopt(PlayerSettings {
            master_volume: 30,
            ..Default::default()
        });
        rig.app.save_settings();
        assert!(!rig.path.exists(), "the player's own file is not written");
        assert_eq!(
            PlayerSettings::load_override(&PlayerSettings::default(), &file).master_volume,
            30
        );
    }

    #[test]
    fn auto_sharpens_the_timer_only_while_the_ticks_are_on_it() {
        let mut rig = rig("auto-timer");
        let app = &mut rig.app;
        app.pace_ticks(None);
        assert!(app.auto_timer.is_some());
        assert_eq!(app.timestep.spin(), AUTO_SPIN);
        app.pace_ticks(Some(VsyncSteps::new(1, 60)));
        assert!(app.vsync.is_some() && app.auto_timer.is_none());
        assert_eq!(app.timestep.spin(), Duration::ZERO);
        assert_eq!(app.timer_note, "not raised (ticks follow presented frames)");

        app.options.timer = Some(TimerMode::Default);
        app.pace_ticks(None);
        assert!(app.auto_timer.is_none(), "--timer was given");
        assert_eq!(app.timestep.spin(), Duration::ZERO);
    }

    #[test]
    fn three_fingers_swiped_down_open_the_settings() {
        let mut rig = rig("settings-swipe");
        let at = |x, y| {
            Some(MappedPoint {
                position: (x, y),
                inside: true,
            })
        };
        // The third finger is in the margin beside the game.
        let fingers = [(1, 100), (2, 200), (3, 0)];
        for (id, x) in fingers {
            let mapped = at(x, 100).map(|point| MappedPoint {
                inside: id != 3,
                ..point
            });
            rig.app.game_touch_at(id, TouchPhase::Started, mapped);
        }
        assert!(!rig.app.session.is_open(), "three fingers resting");
        for (id, x) in fingers {
            rig.app.game_touch_at(id, TouchPhase::Moved, at(x, 200));
        }
        assert!(rig.app.session.is_open());
        assert!(!rig.app.pointer.mouse().left, "the game's finger is let go");
        for (id, x) in fingers {
            rig.app.game_touch_at(id, TouchPhase::Ended, at(x, 200));
        }
        assert!(rig.app.session.is_open());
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

    /// The window pixel in the middle of `bounds`.
    fn middle_of(bounds: wolf_render::overlay::HudBounds) -> (f64, f64) {
        let half = |size: u32| i32::try_from(size / 2).unwrap_or(0);
        (
            f64::from(bounds.x + half(bounds.width)),
            f64::from(bounds.y + half(bounds.height)),
        )
    }

    /// Where `button` of the open quick bar island is.
    fn quick_button(app: &DesktopApp, button: wolf_host_ui::QuickButton) -> (f64, f64) {
        let layout = app.session.quick_bar_layout(WINDOW.0, WINDOW.1);
        let (_, at) = layout
            .buttons
            .iter()
            .find(|(shown, _)| *shown == button)
            .unwrap_or_else(|| panic!("{button:?} is on the strip"));
        middle_of(*at)
    }

    #[test]
    fn the_quick_bar_shows_once_touched_and_owns_its_fingers() {
        use wolf_core::QuickKey;
        let mut rig = rig("quick-touch");
        let app = &mut rig.app;
        assert!(
            !app.session.quick_bar_shown(),
            "a window of the mouse and the keys stays clear"
        );
        app.touch_seen = true;
        app.sync_quick_bar();
        assert!(app.session.quick_bar_shown());

        let handle = middle_of(app.session.quick_bar_layout(WINDOW.0, WINDOW.1).handle);
        assert!(app.quick_bar_touch(1, TouchPhase::Started, handle, WINDOW));
        assert!(app.quick_bar_touch(1, TouchPhase::Ended, handle, WINDOW));
        assert!(app.session.quick_bar().is_expanded());

        let ctrl = quick_button(app, wolf_host_ui::QuickButton::Key(QuickKey::Ctrl));
        assert!(app.quick_bar_touch(2, TouchPhase::Started, ctrl, WINDOW));
        // Its moves and its lift are the island's, wherever they go.
        assert!(app.quick_bar_touch(2, TouchPhase::Moved, (10.0, 10.0), WINDOW));
        app.run_ticks(1, Instant::now());
        assert!(
            app.host
                .input
                .keys
                .is_held(wolf_core::key_input::DIK_LCONTROL)
        );
        assert!(app.quick_bar_touch(2, TouchPhase::Ended, (10.0, 10.0), WINDOW));
        app.run_ticks(1, Instant::now());
        assert!(
            !app.host
                .input
                .keys
                .is_held(wolf_core::key_input::DIK_LCONTROL)
        );
        // A finger off the island is the game's.
        assert!(!app.quick_bar_touch(3, TouchPhase::Started, (10.0, 10.0), WINDOW));
        assert!(!app.quick_bar_touch(3, TouchPhase::Ended, (10.0, 10.0), WINDOW));
    }

    #[test]
    fn the_left_button_presses_the_quick_bar_and_set_opens_the_settings() {
        use wolf_core::QuickKey;
        let mut rig = rig("quick-mouse");
        let app = &mut rig.app;
        app.touch_seen = true;
        app.sync_quick_bar();
        app.cursor = Some(middle_of(
            app.session.quick_bar_layout(WINDOW.0, WINDOW.1).handle,
        ));
        assert!(app.quick_bar_mouse(true, WINDOW));
        assert!(app.quick_bar_mouse(false, WINDOW), "its release too");
        assert!(app.session.quick_bar().is_expanded());

        app.cursor = Some(quick_button(
            app,
            wolf_host_ui::QuickButton::Key(QuickKey::Sub),
        ));
        assert!(app.quick_bar_mouse(true, WINDOW));
        app.on_focused(false);
        assert_eq!(
            app.session.quick_bar_input(),
            InputSnapshot::default(),
            "the focus lost lets go"
        );
        assert!(!app.quick_bar_mouse(false, WINDOW));

        app.cursor = Some(quick_button(app, wolf_host_ui::QuickButton::Settings));
        assert!(app.quick_bar_mouse(true, WINDOW));
        assert!(!app.session.is_open(), "the release acts");
        assert!(app.quick_bar_mouse(false, WINDOW));
        assert!(app.session.is_open());

        // Off the island, the button is not the island's.
        app.session.close();
        app.cursor = Some((10.0, 10.0));
        assert!(!app.quick_bar_mouse(true, WINDOW));
        assert!(!app.quick_bar_mouse(false, WINDOW));
    }

    /// A game on a PC whose pointer has moved to `to` from a little above it.
    fn pointed_at(app: &mut DesktopApp, to: (f64, f64), now: Instant) {
        app.quick_bar_reveal(Some((to.0, to.1 - 1.0)), to, WINDOW, now);
    }

    #[test]
    fn a_pointer_moving_near_the_top_shows_the_handle_for_two_seconds() {
        let mut rig = rig("quick-reveal");
        let app = &mut rig.app;
        app.sync_quick_bar();
        let now = Instant::now();
        assert!(!app.session.quick_bar_shown(), "nothing at the start");
        app.quick_bar_reveal(None, (600.0, 10.0), WINDOW, now);
        app.quick_bar_reveal(Some((600.0, 10.0)), (600.0, 10.0), WINDOW, now);
        assert!(!app.session.quick_bar_shown(), "nor for a still pointer");
        pointed_at(app, (600.0, 500.0), now);
        assert!(!app.session.quick_bar_shown(), "nor lower down");

        pointed_at(app, (100.0, 10.0), now);
        assert!(app.session.quick_bar_shown());
        let later = now + Duration::from_millis(1500);
        pointed_at(app, (600.0, 500.0), later);
        assert!(app.expire_quick_reveal(later).is_some(), "not yet");
        assert!(app.session.quick_bar_shown());
        assert_eq!(app.expire_quick_reveal(now + Duration::from_secs(2)), None);
        assert!(!app.session.quick_bar_shown());
    }

    #[test]
    fn a_click_beside_the_revealed_handle_reaches_the_game() {
        let mut rig = rig("quick-beside");
        let app = &mut rig.app;
        app.sync_quick_bar();
        pointed_at(app, (600.0, 10.0), Instant::now());
        let tab = app.session.quick_bar_layout(WINDOW.0, WINDOW.1).bounds;
        let (x, y) = middle_of(tab);
        for beside in [
            (f64::from(tab.x) - 2.0, y),
            (f64::from(tab.x + tab.width as i32) + 2.0, y),
            (x, f64::from(tab.y + tab.height as i32) + 2.0),
        ] {
            app.cursor = Some(beside);
            assert!(!app.quick_bar_mouse(true, WINDOW), "{beside:?}");
        }
        app.cursor = Some((x, y));
        assert!(app.quick_bar_mouse(true, WINDOW), "the handle takes it");
        assert!(app.quick_bar_mouse(false, WINDOW));
        assert!(app.session.quick_bar().is_expanded());
        // Open, it stays until closed.
        app.expire_quick_reveal(Instant::now() + Duration::from_secs(60));
        assert!(app.session.quick_bar_shown());
    }

    #[test]
    fn the_input_box_hides_the_quick_bar() {
        let mut rig = rig("quick-entry");
        let app = &mut rig.app;
        app.touch_seen = true;
        app.sync_quick_bar();
        app.host.text_entry = Some(wolf_host::TextEntry::new(&wolf_core::TextInputRequest {
            max_chars: 8,
            initial: None,
            cancellable: true,
        }));
        app.sync_quick_bar();
        assert!(!app.session.quick_bar_shown());
    }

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
    fn a_panel_opens_from_the_game_and_the_key_that_closes_it_is_not_the_games() {
        let mut rig = rig("panel");
        let app = &mut rig.app;
        app.input_map
            .handle_key(PhysicalKey::Code(KeyCode::Enter), ElementState::Pressed);
        app.on_mouse_input(ElementState::Pressed, winit::event::MouseButton::Back);
        assert_eq!(app.session.panel(), Some(PlayPanelKind::Messages));
        assert!(app.session.freezes_game());
        assert!(
            !app.input_map.snapshot.action,
            "opening lets go of held keys"
        );
        assert!(key(app, KeyCode::KeyZ));
        assert!(key(app, KeyCode::Escape));
        assert_eq!(app.session.panel(), None);
        assert!(!app.input_map.snapshot.cancel);

        // Its own key closes it too, and so does the settings' key.
        assert!(app.open_panel_from_game(PlayPanelKind::Messages));
        assert!(key(app, KeyCode::PageUp));
        assert_eq!(app.session.panel(), None);
        assert!(app.open_panel_from_game(PlayPanelKind::Messages));
        assert!(key(app, KeyCode::F2));
        assert_eq!(app.session.panel(), None);
        assert!(!app.session.is_open());

        // This run keeps no moments: the press stays the game's.
        assert!(!app.open_panel_from_game(PlayPanelKind::SaveAnywhere));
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
    fn saved_developer_no_clip_is_in_force_from_the_start_and_alt_ctrl_adds_to_it() {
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
        let chord = |app: &mut DesktopApp, code, pressed| {
            assert!(app.no_clip_chord.key(code, pressed));
            app.run_ticks(1, Instant::now());
            app.host.events.world.no_clip
        };
        let mut plain = rig("no-clip-chord-locked");
        chord(&mut plain.app, KeyCode::ControlLeft, true);
        assert!(!chord(&mut plain.app, KeyCode::AltLeft, true), "locked");
        let mut dev = rig_with(
            "no-clip-chord",
            PlayerSettings {
                developer_options: true,
                ..PlayerSettings::default()
            },
        );
        assert!(
            !chord(&mut dev.app, KeyCode::ControlLeft, true),
            "a bare Ctrl is the game's"
        );
        assert!(chord(&mut dev.app, KeyCode::AltLeft, true));
        assert!(!chord(&mut dev.app, KeyCode::ControlLeft, false));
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
    fn f6_pauses_the_ticks_and_the_period_steps_exactly_one_while_paused() {
        let mut unlocked = rig_with(
            "debug-pause",
            PlayerSettings {
                developer_options: true,
                fast_forward_speed: 4,
                ..PlayerSettings::default()
            },
        );
        let app = &mut unlocked.app;
        app.run_ticks(1, Instant::now());
        assert_eq!(app.host.tick_count, 1);
        assert!(app.debug_key(KeyCode::F6, true, false), "F6 is taken");
        assert!(
            app.debug_key(KeyCode::F6, true, true),
            "a repeat is taken but ignored"
        );
        assert!(app.debug_paused);
        app.run_ticks(3, Instant::now());
        assert_eq!(app.host.tick_count, 1, "paused: no tick");
        assert!(app.debug_key(KeyCode::Period, true, false));
        app.fast_forward_held = true;
        app.run_ticks(3, Instant::now());
        assert_eq!(
            app.host.tick_count, 2,
            "one step is one tick, fast-forward or not"
        );
        app.run_ticks(3, Instant::now());
        assert_eq!(app.host.tick_count, 2, "the step was used up");
        app.fast_forward_held = false;
        // Held, the key's typematic repeat steps on.
        assert!(app.debug_key(KeyCode::Period, true, true));
        assert!(app.debug_key(KeyCode::Period, true, true));
        app.run_ticks(1, Instant::now());
        app.run_ticks(1, Instant::now());
        app.run_ticks(1, Instant::now());
        assert_eq!(app.host.tick_count, 4);
        assert!(app.debug_key(KeyCode::Period, true, false));
        assert!(app.debug_key(KeyCode::F6, true, false), "F6 resumes");
        assert!(!app.debug_paused);
        assert_eq!(
            app.pending_frame_steps, 0,
            "a resume drops the steps not taken"
        );
        assert!(
            !app.debug_key(KeyCode::Period, true, false),
            "unpaused, . is the game's"
        );
        app.run_ticks(2, Instant::now());
        assert_eq!(app.host.tick_count, 6);
        let mut locked = rig("debug-pause-locked");
        assert!(
            !locked.app.debug_key(KeyCode::F6, true, false),
            "developer options locked"
        );
        assert!(!locked.app.debug_paused);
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
            .modal_spot(w, h, wolf_host_ui::ModalSpot::Return)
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
        let scale = wolf_host_ui::slint_overlay::scale_for(w, h, 1.0);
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
        assert!(report.starts_with("EasyWolf "), "{report}");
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
        let scale = wolf_host_ui::slint_overlay::scale_for(w, h, 1.0);
        let y = ((h as f32 / scale - 900.0_f32.min(h as f32 / scale - 16.0)) / 2.0 + 28.0) * scale;
        let card = (w as f32 / scale - 16.0).min(760.0);
        let mut x = ((w as f32 / scale + card) / 2.0 - 14.0 - 56.0 - 10.0) * scale;
        while x > w as f32 / 2.0 {
            app.host.hud.handle_click(x as i32, y as i32, w, h);
            app.session.sync_host(&mut app.host, false);
            // The Bundle chip saves a file rather than copying: look past it.
            if app
                .session
                .take_hud_copy()
                .is_some_and(|clip| clip.copy != wolf_host_ui::slint_hud::HudCopy::Bundle)
            {
                break;
            }
            x -= 3.0;
        }
        assert!(x > w as f32 / 2.0, "a copy chip was found");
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
            .modal_spot(w, h, wolf_host_ui::ModalSpot::OpacityLeft)
            .unwrap();
        let (right, _) = app
            .session
            .modal_spot(w, h, wolf_host_ui::ModalSpot::OpacityRight)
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
    fn kiosk() -> wolf_host::pack_config::SettingsPolicy {
        wolf_host::pack_config::PackConfig::from_preset(wolf_host::pack_config::PackPreset::Kiosk)
            .resolve(wolf_host::pack_config::TargetPlatform::Desktop)
    }

    #[test]
    fn a_pack_with_no_settings_leaves_f2_to_the_game() {
        let mut packed = rig_with_policy("pack-no-settings", PlayerSettings::default(), kiosk());
        assert!(!key(&mut packed.app, KeyCode::F2), "not taken");
        assert!(!packed.app.session.is_open());
        let mut full = rig("pack-full-settings");
        assert!(key(&mut full.app, KeyCode::F2));
        assert!(full.app.session.is_open());
    }

    #[test]
    fn a_pack_with_no_developer_hud_leaves_f3_to_the_game() {
        let mut packed = rig_with_policy("pack-no-hud", PlayerSettings::default(), kiosk());
        assert!(!packed.app.hud_press(HudKey::Engine, false), "not taken");
        assert!(!packed.app.host.hud.is_open());
        let mut full = rig("pack-full-hud");
        assert!(full.app.hud_press(HudKey::Engine, false));
        assert!(full.app.host.hud.is_open());
    }

    #[test]
    fn a_locked_hud_mode_also_closes_f3() {
        let policy = wolf_host::pack_config::PackConfig::parse(
            "preset = \"full\"\n[locked]\nhud_mode = \"detailed\"\n",
        )
        .resolve(wolf_host::pack_config::TargetPlatform::Desktop);
        let mut rig = rig_with_policy("pack-locked-hud", PlayerSettings::default(), policy);
        assert!(!rig.app.hud_press(HudKey::Engine, false));
        assert!(!rig.app.host.hud.is_open());
    }

    #[test]
    fn without_the_fullscreen_toggle_f4_and_f11_do_nothing_but_f12_still_works() {
        let open = DesktopWindowConfig::default();
        let closed = DesktopWindowConfig {
            allow_fullscreen_toggle: false,
            ..open
        };
        for key in [SystemKey::ToggleFullscreen, SystemKey::ChangeScreenSize] {
            assert!(system_key_allowed(open, key));
            assert!(!system_key_allowed(closed, key));
        }
        assert!(system_key_allowed(closed, SystemKey::ReturnToTitle));
    }

    #[test]
    fn the_window_starts_as_the_pack_says() {
        let size = LogicalSize::new(640, 480);
        let plain = window_attributes("t", size, None, DesktopWindowConfig::default());
        assert!(plain.resizable);
        assert!(plain.fullscreen.is_none());
        let pack = DesktopWindowConfig {
            fullscreen: true,
            resizable: false,
            ..DesktopWindowConfig::default()
        };
        let packed = window_attributes("t", size, None, pack);
        assert!(!packed.resizable);
        assert_eq!(packed.fullscreen, Some(Fullscreen::Borderless(None)));
    }
}
