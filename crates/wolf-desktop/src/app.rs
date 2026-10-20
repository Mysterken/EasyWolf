//! winit application: window, fixed 60 Hz tick loop, and softbuffer presentation.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{Ime, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::{Window, WindowAttributes, WindowId};
use wolf_host::{EngineHost, EntryKey};

use crate::input_map::InputMap;
use crate::scaler::scale_framebuffer;
use crate::text_entry::entry_key;
use crate::timestep::FixedTimestep;

type Surface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

/// The window and its presentation surface, created once the event loop resumes.
struct Presenter {
    // Field order is drop order: the surface goes before its context and window.
    surface: Surface,
    _context: softbuffer::Context<Arc<Window>>,
    window: Arc<Window>,
    size: PhysicalSize<u32>,
}

impl Presenter {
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

    /// Scales `host`'s frame into the window. Skipped while minimized.
    fn present(&mut self, host: &EngineHost) {
        if self.size.width == 0 || self.size.height == 0 {
            return;
        }
        let mut buffer = match self.surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(e) => {
                eprintln!("Failed to acquire surface buffer: {e}");
                return;
            }
        };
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
        }
    }
}

/// The desktop host: forwards keyboard input to the engine, ticks it at a fixed
/// rate, and presents each new frame scaled to the window.
pub struct DesktopApp {
    host: EngineHost,
    input_map: InputMap,
    title: String,
    /// Initial window size as a multiple of the logical resolution.
    scale: u32,
    timestep: FixedTimestep,
    presenter: Option<Presenter>,
}

impl DesktopApp {
    /// The windowed host: keyboard inputs (command 122 source 3) open the
    /// input box and wait for the player.
    pub fn new(mut host: EngineHost, title: String, fps: u32, scale: u32) -> Self {
        host.interactive_text_input = true;
        host.use_high_res_ui();
        Self {
            host,
            input_map: InputMap::new(),
            title,
            scale: scale.max(1),
            timestep: FixedTimestep::new(fps, Instant::now()),
            presenter: None,
        }
    }
}

impl ApplicationHandler for DesktopApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_some() {
            return;
        }
        let size = LogicalSize::new(
            self.host.framebuffer.width.saturating_mul(self.scale),
            self.host.framebuffer.height.saturating_mul(self.scale),
        );
        let attributes = WindowAttributes::default()
            .with_title(&self.title)
            .with_inner_size(size);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                eprintln!("Failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        match Presenter::new(window) {
            Ok(presenter) => {
                presenter.window.request_redraw();
                self.presenter = Some(presenter);
                self.timestep.reset(Instant::now());
            }
            Err(e) => {
                eprintln!("Failed to create presentation surface: {e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } => {
                // The input box takes the presses while it is open; releases
                // still reach the gamepad map so no key stays held.
                if self.host.text_entry.is_some() && event.state.is_pressed() {
                    if let Some(key) =
                        entry_key(&event.logical_key, event.text.as_deref(), event.repeat)
                    {
                        self.host.text_entry_key(key);
                    }
                } else {
                    self.input_map.handle_key(event.physical_key, event.state);
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.host.text_entry_key(EntryKey::Text(text)),
            // Releases are not delivered while unfocused; never leave keys stuck.
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.input_map.release_all();
                }
                self.host.set_window_active(focused);
            }
            WindowEvent::Resized(size) => {
                if let Some(presenter) = &mut self.presenter {
                    presenter.resize(size);
                    presenter.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.host.render();
                if let Some(presenter) = &mut self.presenter {
                    presenter.present(&self.host);
                }
            }
            _ => {}
        }
    }

    /// Runs the ticks that are due, requests a redraw if any ran, and sleeps
    /// until the next one.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(presenter) = &self.presenter else {
            return;
        };
        let ticks = self.timestep.advance(Instant::now());
        if ticks > 0 {
            let typing = self.host.text_entry.is_some();
            self.host.input = self.input_map.snapshot;
            for _ in 0..ticks {
                self.host.step();
            }
            // An input box opened: keys held until now are let go, and the
            // input method may compose text for it.
            let opened = self.host.text_entry.is_some();
            if opened != typing {
                if opened {
                    self.input_map.release_all();
                }
                presenter.window.set_ime_allowed(opened);
            }
            presenter.window.request_redraw();
        }
        if self.host.should_exit {
            event_loop.exit();
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.timestep.next_tick()));
    }
}
