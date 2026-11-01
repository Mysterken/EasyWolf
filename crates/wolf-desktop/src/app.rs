//! winit application: window, fixed 60 Hz tick loop, and presentation through
//! wgpu or, as a fallback, softbuffer.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::PhysicalKey;
use winit::window::{Icon, Window, WindowAttributes, WindowId};
use wolf_core::InputSnapshot;
use wolf_host::pacing::DisplayFacts;
use wolf_host::precise_wait::SystemWaitClock;
use wolf_host::vsync_steps::VsyncSteps;
use wolf_host::{EngineHost, EntryKey, MappedPoint, PointerInput};
use wolf_render::{HudKey, PacingHud};

use crate::input_map::{InputMap, hud_key, is_no_clip_key};
use crate::options::PacingOptions;
use crate::pacing_session::{PacingSession, PresentTiming};
use crate::pointer_map::{Geometry, button_bit, view_rect};
use crate::scaler::scale_framebuffer;
use crate::text_entry::entry_key;
use crate::tick_source::{
    TickChoice, TimerTicks, choose_tick_source, describe_monitor, describe_tick_source,
};
use crate::wgpu_presenter::{self, PresenterSettings, WgpuPresenter};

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
    fn present(&mut self, host: &EngineHost) -> PresentTiming {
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
        scale_framebuffer(
            host.presentation(),
            &mut buffer,
            self.size.width,
            self.size.height,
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

/// Environment variable choosing the presentation backend.
const RENDERER_VAR: &str = "EASYWOLF_RENDERER";

/// Which presentation backend to use, from `EASYWOLF_RENDERER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RendererPreference {
    /// wgpu, or softbuffer when the GPU cannot be initialized.
    #[default]
    Auto,
    /// wgpu only: an initialization failure is an error.
    Wgpu,
    /// softbuffer only.
    Softbuffer,
}

impl RendererPreference {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "wgpu" => Some(Self::Wgpu),
            "softbuffer" => Some(Self::Softbuffer),
            _ => None,
        }
    }

    /// The preference set in the environment; unset or unrecognized is `Auto`.
    fn from_env() -> Self {
        match std::env::var(RENDERER_VAR) {
            Ok(value) => Self::parse(&value).unwrap_or_else(|| {
                eprintln!(
                    "warning: {RENDERER_VAR}={value:?} is not auto, wgpu or softbuffer; using auto"
                );
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }
}

/// The backend `select_renderer` settled on.
enum Chosen<G, S> {
    Wgpu(G),
    Softbuffer(S),
}

/// Applies `preference`: `Auto` tries `wgpu` and falls back to `softbuffer`
/// when it fails, `Wgpu` propagates the failure, `Softbuffer` never tries wgpu.
fn select_renderer<G, S>(
    preference: RendererPreference,
    wgpu: impl FnOnce() -> Result<G, String>,
    softbuffer: impl FnOnce() -> Result<S, String>,
) -> Result<Chosen<G, S>, String> {
    match preference {
        RendererPreference::Softbuffer => softbuffer().map(Chosen::Softbuffer),
        RendererPreference::Wgpu => wgpu().map(Chosen::Wgpu),
        RendererPreference::Auto => match wgpu() {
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
    /// Opens the backend `EASYWOLF_RENDERER` asks for on `window`, whose frame is `frame_size`.
    fn new(
        window: Arc<Window>,
        frame_size: (u32, u32),
        settings: PresenterSettings,
    ) -> Result<Self, String> {
        let chosen = select_renderer(
            RendererPreference::from_env(),
            || WgpuPresenter::new(window.clone(), frame_size, settings).map_err(|e| e.to_string()),
            || SoftbufferPresenter::new(window.clone()).map_err(|e| e.to_string()),
        )?;
        Ok(match chosen {
            Chosen::Wgpu(presenter) => {
                println!("Presenting with wgpu");
                Self::Wgpu(Box::new(presenter))
            }
            Chosen::Softbuffer(presenter) => {
                println!("Presenting with softbuffer");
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

    /// Shows the host's frame, and reports what that took.
    fn present(&mut self, host: &EngineHost) -> PresentTiming {
        match self {
            Self::Wgpu(presenter) => presenter.present(host),
            Self::Softbuffer(presenter) => presenter.present(host),
        }
    }

    /// What the presenter is, for the pacing facts.
    fn describe(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::Wgpu(presenter) => presenter.describe(),
            Self::Softbuffer(_) => vec![("presenter", "softbuffer (CPU scaling)".to_owned())],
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
            Self::Wgpu(presenter) if presenter.integer_scale() => Geometry::Whole,
            Self::Wgpu(_) => Geometry::Fractional,
            Self::Softbuffer(_) => Geometry::Integer,
        }
    }
}

/// The desktop host: forwards keyboard input to the engine, ticks it at a fixed
/// rate, and presents each new frame scaled to the window.
pub struct DesktopApp {
    host: EngineHost,
    input_map: InputMap,
    /// The mouse and the first finger on a touch screen.
    pointer: PointerInput,
    /// Where the mouse last was, in window pixels: a button press carries no
    /// position of its own.
    cursor: Option<(f64, f64)>,
    title: String,
    /// The window icon, when the game ships one.
    icon: Option<Icon>,
    /// Initial window size as a multiple of the logical resolution.
    scale: u32,
    timestep: TimerTicks,
    /// The game's frame rate.
    fps: u32,
    /// The frame-locked schedule, when `--tick-source vsync` applies: ticks run on
    /// presented frames and `timestep` is idle. `None`: the timer schedules ticks.
    vsync: Option<VsyncSteps>,
    /// The presentation and pacing switches of the command line.
    options: PacingOptions,
    /// When the host was made: the clock the HUD's frame rate counts by.
    started: Instant,
    presenter: Option<PresenterBackend>,
    /// The frame pacing of this run: the overlay's line, the log and the summary.
    pacing: PacingSession,
    /// How the timer resolution stands, for the facts.
    timer_note: String,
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
        options: PacingOptions,
        timer_note: String,
    ) -> Self {
        host.interactive_text_input = true;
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
            title,
            icon,
            scale: scale.max(1),
            timestep: TimerTicks::new(fps, Instant::now(), options.spin()),
            fps,
            vsync: None,
            options,
            started,
            presenter: None,
            pacing,
            timer_note,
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
            self.host.events.world.no_clip = event.state.is_pressed();
            return false;
        }
        let Some(key) = hud_key(code) else {
            return false;
        };
        if !event.state.is_pressed() {
            return false;
        }
        // Holding an arrow pages on; the other keys act once per press.
        let paging = matches!(key, HudKey::PageNext | HudKey::PagePrevious);
        if event.repeat && !paging {
            return key != HudKey::Close || self.host.hud.is_open();
        }
        self.host.hud.handle(key)
    }

    /// A window position on the game's screen, through the way the active
    /// presenter drew the game in the window (the margins around it are not
    /// the game). `None` before there is a window.
    fn map_point(&self, position: (f64, f64)) -> Option<MappedPoint> {
        let (view, screen) = self.view()?;
        view.map(position, screen)
    }

    /// Where the game is drawn in the window, and the game's size in its own pixels.
    fn view(&self) -> Option<(wolf_host::ViewRect, (u32, u32))> {
        let presenter = self.presenter.as_ref()?;
        let size = presenter.window().inner_size();
        let frame = self.host.presentation();
        let view = view_rect(
            presenter.geometry(),
            (size.width, size.height),
            (frame.width, frame.height),
        );
        Some((
            view,
            (self.host.framebuffer.width, self.host.framebuffer.height),
        ))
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

impl ApplicationHandler for DesktopApp {
    /// The window and its GPU surface go while the event loop still holds
    /// the display connection: dropped after it (with the app, once
    /// `run_app` returns), the surface talks to a closed connection.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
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
            .with_title(&self.title)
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
        match PresenterBackend::new(window, frame_size, PresenterSettings::from(&self.options)) {
            Ok(presenter) => {
                let refresh = presenter
                    .window()
                    .current_monitor()
                    .and_then(|monitor| monitor.refresh_rate_millihertz());
                let choice = choose_tick_source(
                    self.options.tick_source,
                    presenter.waits_for_display(),
                    refresh,
                    self.fps,
                );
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
                self.presenter = Some(presenter);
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
            WindowEvent::KeyboardInput { event, .. } => {
                self.pacing.note_input(Instant::now());
                // The input box takes the presses while it is open; releases
                // still reach the gamepad map so no key stays held.
                if self.host.text_entry.is_some() && event.state.is_pressed() {
                    if let Some(key) =
                        entry_key(&event.logical_key, event.text.as_deref(), event.repeat)
                    {
                        self.host.text_entry_key(key);
                    }
                } else if !self.hud_input(&event) {
                    self.input_map.handle_key(event.physical_key, event.state);
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.host.text_entry_key(EntryKey::Text(text)),
            WindowEvent::CursorMoved { position, .. } => {
                let position = (position.x, position.y);
                self.cursor = Some(position);
                self.pointer.cursor(self.map_point(position));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.pacing.note_input(Instant::now());
                if let Some(bit) = button_bit(button) {
                    let at = self.cursor.and_then(|position| self.map_point(position));
                    self.pointer.button(bit, state == ElementState::Pressed, at);
                }
            }
            // A touch screen: the first finger on the game is the left button,
            // or the right one after a long press.
            WindowEvent::Touch(touch) => {
                self.pacing.note_input(Instant::now());
                self.feed_pointer_scale();
                let at = self.map_point((touch.location.x, touch.location.y));
                match touch.phase {
                    TouchPhase::Started => {
                        self.pointer.touch_start(touch.id, at);
                    }
                    TouchPhase::Moved => {
                        self.pointer.touch_move(touch.id, at);
                        // Touch navigation is off on the desktop unless a
                        // touch screen's player turns it on.
                        self.host.assist_drag(&mut self.pointer);
                    }
                    TouchPhase::Ended => {
                        self.pointer.touch_end(touch.id);
                        self.host.assist_drag(&mut self.pointer);
                        // The tap assist is off on the desktop unless a
                        // touch screen's player turns it on.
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
                    self.host.events.world.no_clip = false;
                    self.input_map.release_all();
                    self.pointer.release_all();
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
                let began = Instant::now();
                self.host.render();
                let rendered = began.elapsed();
                self.host.record_draw(rendered);
                if let Some(presenter) = &mut self.presenter {
                    let timing = presenter.present(&self.host);
                    if timing.shown {
                        self.pacing.note_render(rendered);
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
                    let size = presenter.window().inner_size();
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

    /// Simulates `ticks` ticks with the input the window has seen so far; the first
    /// was scheduled for `first_due`.
    fn run_ticks(&mut self, ticks: u32, first_due: Instant) {
        if ticks == 0 {
            return;
        }
        let typing = self.host.text_entry.is_some();
        // A finger resting on the game turns into a right click.
        self.pointer.advance(self.timestep.elapsed(ticks));
        self.host.input = InputSnapshot {
            mouse: self.pointer.mouse(),
            ..self.input_map.snapshot
        };
        let began = Instant::now();
        for _ in 0..ticks {
            self.host.step();
        }
        let now = Instant::now();
        self.host.record_ticks(
            now.saturating_duration_since(self.started),
            ticks,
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::Cell;

    #[test]
    fn preference_parses_the_three_backends_case_insensitively() {
        assert_eq!(
            RendererPreference::parse("auto"),
            Some(RendererPreference::Auto)
        );
        assert_eq!(
            RendererPreference::parse("wgpu"),
            Some(RendererPreference::Wgpu)
        );
        assert_eq!(
            RendererPreference::parse(" SoftBuffer "),
            Some(RendererPreference::Softbuffer)
        );
        assert_eq!(RendererPreference::parse("opengl"), None);
        assert_eq!(RendererPreference::parse(""), None);
        assert_eq!(RendererPreference::default(), RendererPreference::Auto);
    }

    /// Runs `select_renderer` with stub backends; returns the choice (`"wgpu"` /
    /// `"softbuffer"`, or the error) and whether each backend was tried.
    fn select(
        preference: RendererPreference,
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
    fn softbuffer_preference_never_tries_wgpu() {
        assert_eq!(
            select(RendererPreference::Softbuffer, true, true),
            (Ok("softbuffer"), false, true)
        );
    }

    #[test]
    fn wgpu_preference_propagates_an_initialization_failure() {
        assert_eq!(
            select(RendererPreference::Wgpu, true, true),
            (Ok("wgpu"), true, false)
        );
        assert_eq!(
            select(RendererPreference::Wgpu, false, true),
            (Err("no adapter".to_string()), true, false)
        );
    }

    #[test]
    fn auto_prefers_wgpu_and_falls_back_to_softbuffer() {
        assert_eq!(
            select(RendererPreference::Auto, true, true),
            (Ok("wgpu"), true, false)
        );
        assert_eq!(
            select(RendererPreference::Auto, false, true),
            (Ok("softbuffer"), true, true)
        );
    }

    #[test]
    fn auto_reports_the_softbuffer_error_when_both_fail() {
        assert_eq!(
            select(RendererPreference::Auto, false, false),
            (Err("no display".to_string()), true, true)
        );
    }
}
