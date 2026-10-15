// crates/wolf-web/src/lib.rs
//! `EasyWolf` in the browser: the shared [`EngineHost`] on a `<canvas>`.
//!
//! The page fetches the game's `Data` folder and hands each file to
//! [`WebGame::add_file`] (a browser cannot list a server's folders), then
//! calls [`WebGame::start`]. From then on `requestAnimationFrame` ticks the
//! game at its own rate ([`clock::TickClock`]), each frame is copied to the
//! canvas ([`canvas::CanvasPresenter`]), and `keydown` / `keyup` on the
//! window drive the game keys ([`input::KeyMap`]) and the input box.
//!
//! Without files the game is the synthetic room. There is no audio yet,
//! and saves last until the page is closed ([`folder::WebFolder`]).

pub mod canvas;
pub mod clock;
pub mod folder;
pub mod input;

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use web_sys::{Document, HtmlCanvasElement, KeyboardEvent, Window};
use wolf_core::SeededRandom;
use wolf_host::{AssetLoader, EngineHost, GameFiles, MemoryFiles};

use crate::canvas::CanvasPresenter;
use crate::clock::TickClock;
use crate::folder::WebFolder;
use crate::input::{KeyMap, entry_key};

/// The game before it starts: the `Data` folder as the page fetched it.
#[wasm_bindgen]
#[derive(Debug, Default)]
pub struct WebGame {
    files: MemoryFiles,
    game_step_unit: bool,
}

#[wasm_bindgen]
impl WebGame {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the file at `path` of the `Data` folder (relative to it, such
    /// as `MapData/SampleMapA.mps`).
    pub fn add_file(&mut self, path: &str, bytes: Vec<u8>) {
        self.files.insert(path, bytes);
    }

    /// The files added so far.
    #[wasm_bindgen(getter)]
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Moves the characters in the game's own unit (half tiles in
    /// the Sample Game) instead of whole tiles, as the desktop's
    /// `EASYWOLF_GAME_STEP_UNIT=1` does.
    pub fn use_game_step_unit(&mut self) {
        self.game_step_unit = true;
    }

    /// Boots the game on `<canvas id="{canvas_id}">` and runs it until the
    /// page closes. Sets the document title to the game's.
    pub fn start(self, canvas_id: &str) -> Result<(), JsValue> {
        let window = web_sys::window().ok_or("no window")?;
        let document = window.document().ok_or("no document")?;
        let canvas: HtmlCanvasElement = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| format!("no element #{canvas_id}"))?
            .dyn_into()?;

        let files = (!self.files.is_empty()).then(|| Rc::new(self.files) as Rc<dyn GameFiles>);
        let loaded = AssetLoader::load_from(files.clone());
        log(&format!(
            "EasyWolf: {} ({}x{}, {} fps), map {}x{}, {} events{}",
            loaded.title,
            loaded.resolution_width,
            loaded.resolution_height,
            loaded.fps,
            loaded.map.width,
            loaded.map.height,
            loaded.map.events.len(),
            if loaded.synthetic.is_empty() {
                String::new()
            } else {
                format!("; synthetic: {}", loaded.synthetic.join(", "))
            }
        ));
        document.set_title(&loaded.title);
        let fps = loaded.fps;
        let mut host = EngineHost::new(loaded);
        host.set_game_folder(Rc::new(WebFolder::new(files)));
        host.interactive_text_input = true;
        // A new run rolls new numbers; Date.now() is whole milliseconds.
        #[allow(clippy::cast_possible_truncation)]
        let seed = js_sys::Date::now() as u64;
        host.events.world.random = SeededRandom::new(seed);
        if self.game_step_unit {
            host.use_game_step_unit();
        }
        host.set_window_active(document.has_focus().unwrap_or(true));
        host.render();

        let mut presenter =
            CanvasPresenter::new(canvas, host.framebuffer.width, host.framebuffer.height)?;
        presenter.present(&host.framebuffer)?;
        presenter.canvas().focus()?;
        let runner = Rc::new(RefCell::new(Runner {
            host,
            keys: KeyMap::new(),
            clock: TickClock::new(fps),
            presenter,
            document,
        }));
        listen(&window, &runner)?;
        run_frames(&window, runner)
    }
}

/// The running game and what it is shown on.
struct Runner {
    host: EngineHost,
    keys: KeyMap,
    clock: TickClock,
    presenter: CanvasPresenter,
    document: Document,
}

impl Runner {
    /// Runs the ticks due at `now` (a `requestAnimationFrame` timestamp)
    /// and presents the frame if any ran.
    fn frame(&mut self, now: f64) {
        let ticks = self.clock.advance(now);
        if ticks == 0 {
            return;
        }
        let typing = self.host.text_entry.is_some();
        self.host.input = self.keys.snapshot;
        for _ in 0..ticks {
            self.host.step();
        }
        // An input box opened: keys held until now are let go.
        if !typing && self.host.text_entry.is_some() {
            self.keys.release_all();
        }
        self.host.render();
        if let Err(error) = self.presenter.present(&self.host.framebuffer) {
            web_sys::console::error_1(&error);
        }
    }

    /// The input box takes the presses while it is open; releases still
    /// reach the key map so no key stays held.
    fn key(&mut self, event: &KeyboardEvent, pressed: bool) {
        let bound = if pressed && self.host.text_entry.is_some() {
            let edit = entry_key(&event.key(), event.repeat());
            let used = edit.is_some();
            if let Some(edit) = edit {
                self.host.text_entry_key(edit);
            }
            used
        } else {
            self.keys.handle(&event.code(), pressed)
        };
        if bound && self.owns_keys() {
            event.prevent_default();
        }
    }

    /// Whether the game has the keyboard: the canvas, or nothing else on
    /// the page, has focus. The game's keys then do not scroll the page.
    fn owns_keys(&self) -> bool {
        match self.document.active_element() {
            None => true,
            Some(active) => {
                let active = JsValue::from(active);
                active == JsValue::from(self.presenter.canvas().clone())
                    || self
                        .document
                        .body()
                        .is_some_and(|body| active == JsValue::from(body))
            }
        }
    }

    /// Releases are not delivered while the page is unfocused; never leave
    /// keys stuck.
    fn focus(&mut self, focused: bool) {
        if !focused {
            self.keys.release_all();
        }
        self.host.set_window_active(focused);
    }
}

/// Attaches the keyboard and focus listeners to `window`. They live as
/// long as the page.
fn listen(window: &Window, runner: &Rc<RefCell<Runner>>) -> Result<(), JsValue> {
    for (name, pressed) in [("keydown", true), ("keyup", false)] {
        let runner = runner.clone();
        let listener = Closure::<dyn FnMut(KeyboardEvent)>::new(move |event: KeyboardEvent| {
            runner.borrow_mut().key(&event, pressed);
        });
        window.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    for (name, focused) in [("focus", true), ("blur", false)] {
        let runner = runner.clone();
        let listener = Closure::<dyn FnMut()>::new(move || runner.borrow_mut().focus(focused));
        window.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    Ok(())
}

/// Runs [`Runner::frame`] on every animation frame, from the next one on.
fn run_frames(window: &Window, runner: Rc<RefCell<Runner>>) -> Result<(), JsValue> {
    type FrameCallback = Closure<dyn FnMut(f64)>;
    // The callback requests the next frame with itself.
    let callback: Rc<RefCell<Option<FrameCallback>>> = Rc::new(RefCell::new(None));
    let next = callback.clone();
    let frame_window = window.clone();
    *callback.borrow_mut() = Some(Closure::new(move |now: f64| {
        runner.borrow_mut().frame(now);
        if let Some(next) = next.borrow().as_ref()
            && let Err(error) = frame_window.request_animation_frame(next.as_ref().unchecked_ref())
        {
            web_sys::console::error_1(&error);
        }
    }));
    let first = callback.borrow();
    let first = first.as_ref().ok_or("no frame callback")?;
    window.request_animation_frame(first.as_ref().unchecked_ref())?;
    Ok(())
}

fn log(message: &str) {
    web_sys::console::log_1(&JsValue::from_str(message));
}
