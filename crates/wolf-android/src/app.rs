// crates/wolf-android/src/app.rs
//! winit application for Android: the activity's window and softbuffer
//! surface come and go with its lifecycle, a fixed 60 Hz tick loop drives
//! the engine, and the touch gamepad is drawn over each presented frame.
//!
//! Android destroys the `ANativeWindow` when the activity stops
//! (`Suspended`); drawing to it afterwards crashes the process, so the
//! surface and the window are dropped there and rebuilt on `Resumed`. The
//! engine itself lives on across the gap.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, Ime, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowAttributes, WindowId};
use wolf_host::{EngineHost, EntryKey};

use crate::audio::AudioControl;
use crate::hud::draw_hud;
use crate::input::{TouchControl, TouchTracker};
use crate::scaler::blit_framebuffer;
use crate::text_entry::entry_key;
use crate::timestep::FixedTimestep;

type Surface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

/// The window and its presentation surface, alive between `Resumed` and
/// `Suspended`.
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
                Err(e) => {
                    // Folding or unfolding makes the system destroy and recreate
                    // the native window; bind a fresh surface to it.
                    log::warn!("Failed to resize surface: {e}; re-creating it");
                    self.recreate_surface(w, h, size);
                }
            }
        }
    }

    fn recreate_surface(&mut self, w: NonZeroU32, h: NonZeroU32, size: PhysicalSize<u32>) {
        let rebuilt = softbuffer::Context::new(self.window.clone()).and_then(|context| {
            let mut surface = softbuffer::Surface::new(&context, self.window.clone())?;
            surface.resize(w, h)?;
            Ok((context, surface))
        });
        match rebuilt {
            Ok((context, surface)) => {
                self.surface = surface;
                self._context = context;
                self.size = size;
            }
            Err(e) => log::warn!("Failed to re-create the surface: {e}"),
        }
    }

    /// Scales `host`'s frame into the screen and draws the gamepad over it.
    fn present(&mut self, host: &EngineHost, tracker: &TouchTracker) {
        let PhysicalSize { width, height } = self.size;
        if width == 0 || height == 0 {
            return;
        }
        let mut buffer = match self.surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(e) => {
                log::warn!("Failed to acquire surface buffer: {e}");
                return;
            }
        };
        blit_framebuffer(host.presentation(), &mut buffer, width, height);
        draw_hud(&mut buffer, width, height, tracker);
        self.window.pre_present_notify();
        if let Err(e) = buffer.present() {
            log::warn!("Failed to present frame: {e}");
        }
    }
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

/// The mobile host: touches and keys to the engine, ticked at a fixed rate,
/// each new frame presented scaled to the screen.
pub struct MobileApp {
    host: EngineHost,
    tracker: TouchTracker,
    /// The Back button is held: a cancel press.
    back_held: bool,
    timestep: FixedTimestep,
    presenter: Option<Presenter>,
    /// Pauses the host's audio while the activity is in the background.
    audio: AudioControl,
}

impl MobileApp {
    /// The mobile host for `host`, ticking at `fps`: keyboard inputs
    /// (command 122 source 3) open the input box and wait for the player.
    pub fn new(mut host: EngineHost, fps: u32) -> Self {
        host.interactive_text_input = true;
        host.use_high_res_ui();
        Self {
            host,
            tracker: TouchTracker::new(0, 0),
            back_held: false,
            timestep: FixedTimestep::new(fps, Instant::now()),
            presenter: None,
            audio: AudioControl::default(),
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
        match phase {
            TouchPhase::Started => self.tracker.press(id, x, y),
            TouchPhase::Moved => self.tracker.moved(id, x, y),
            TouchPhase::Ended | TouchPhase::Cancelled => self.tracker.release(id),
        }
    }

    /// The screen changed size: the controls are laid out again.
    fn on_resize(&mut self, size: PhysicalSize<u32>) {
        self.tracker.resize(size.width, size.height);
        if let Some(presenter) = &mut self.presenter {
            presenter.resize(size);
        }
    }

    /// A key press or release. The Back button is the cancel key while the
    /// game runs, and cancels the input box while it is open; an input box
    /// that cannot be cancelled is submitted instead, as Back is how the soft
    /// keyboard is dismissed and the player must not be stuck behind it.
    pub fn on_key(&mut self, logical: &Key, text: Option<&str>, state: ElementState, repeat: bool) {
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
        } else if matches!(logical, Key::Named(NamedKey::BrowserBack)) {
            self.back_held = state.is_pressed();
        }
    }

    /// Text the input method committed. Soft keyboards send their Enter / Done
    /// action as a newline in the commit: that submits instead of typing.
    fn on_ime_commit(&mut self, text: String) {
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

    /// The gamepad state for the next tick: the touches, and Back as cancel.
    fn input(&self) -> wolf_core::InputSnapshot {
        let mut snapshot = self.tracker.snapshot();
        if self.back_held {
            snapshot.cancel = true;
            if let Some(dik) = wolf_core::dik_code("Escape") {
                snapshot.keys.set(dik, true);
            }
        }
        snapshot
    }

    /// Runs the ticks that are due at `now` with the current input.
    pub fn tick(&mut self, now: Instant) -> TickReport {
        let ticks = self.timestep.advance(now);
        let mut text_entry = None;
        if ticks > 0 {
            let typing = self.host.text_entry.is_some();
            self.host.input = self.input();
            for _ in 0..ticks {
                self.host.step();
            }
            text_entry = self.follow_text_entry(typing);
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
        self.tracker.release_all();
        self.back_held = false;
        Some(open)
    }

    /// The activity lost its window: nothing may be drawn until the next
    /// `Resumed`, and no lift events will arrive for the fingers down.
    pub fn suspend(&mut self) {
        self.presenter = None;
        self.tracker.release_all();
        self.back_held = false;
        self.host.set_window_active(false);
        self.host.input = wolf_core::InputSnapshot::default();
        self.audio.pause();
    }

    fn resume(&mut self, window: Arc<Window>) -> Result<(), softbuffer::SoftBufferError> {
        let presenter = Presenter::new(window)?;
        self.tracker
            .resize(presenter.size.width, presenter.size.height);
        presenter.window.request_redraw();
        presenter
            .window
            .set_ime_allowed(self.host.text_entry.is_some());
        self.presenter = Some(presenter);
        self.host.set_window_active(true);
        self.audio.resume();
        self.timestep.reset(Instant::now());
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

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Touch(touch) => {
                self.on_touch(touch.id, touch.phase, touch.location.x, touch.location.y);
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
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.tracker.release_all();
                    self.back_held = false;
                }
                self.host.set_window_active(focused);
            }
            WindowEvent::Resized(size) => {
                self.on_resize(size);
                if let Some(presenter) = &self.presenter {
                    presenter.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.host.render();
                if let Some(presenter) = &mut self.presenter {
                    presenter.present(&self.host, &self.tracker);
                }
            }
            _ => {}
        }
    }

    /// Runs the ticks that are due, requests a redraw if any ran, and sleeps
    /// until the next one. With no window the loop just waits for `Resumed`.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_none() {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let report = self.tick(Instant::now());
        if let Some(presenter) = &self.presenter {
            if let Some(opened) = report.text_entry {
                presenter.window.set_ime_allowed(opened);
            }
            if report.ticks > 0 {
                presenter.window.request_redraw();
            }
        }
        if self.host.should_exit {
            event_loop.exit();
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.timestep.next_tick()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::{InputSnapshot, TextInputRequest};
    use wolf_host::{AssetLoader, TextEntry};

    const W: u32 = 2400;
    const H: u32 = 1080;

    fn app() -> MobileApp {
        let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
        app.on_resize(PhysicalSize::new(W, H));
        app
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
    fn the_back_button_is_the_cancel_key() {
        let mut app = app();
        app.on_key(&back(), None, ElementState::Pressed, false);
        tick(&mut app);
        assert!(app.host().input.cancel);
        app.on_key(&back(), None, ElementState::Released, false);
        tick(&mut app);
        assert!(!app.host().input.cancel);
    }

    #[test]
    fn other_keys_do_nothing_outside_the_input_box() {
        let mut app = app();
        app.on_key(
            &Key::Character("z".into()),
            Some("z"),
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
        assert!(!app.back_held);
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
        assert!(!app.back_held, "and the game saw no cancel press");
    }

    #[test]
    fn suspending_lets_go_of_everything() {
        let mut app = app();
        let confirm = app.tracker().layout().confirm;
        app.on_touch(1, TouchPhase::Started, confirm.x, confirm.y);
        app.on_key(&back(), None, ElementState::Pressed, false);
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

    #[test]
    fn the_host_uses_the_high_resolution_ui_and_interactive_input() {
        let mut app = app();
        assert!(app.host().interactive_text_input);
        app.host.render();
        let frame = app.host().presentation();
        assert_eq!((frame.width, frame.height), (640, 480));
    }
}
