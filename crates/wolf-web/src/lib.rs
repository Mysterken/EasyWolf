// crates/wolf-web/src/lib.rs
//! `EasyWolf` in the browser: the shared [`EngineHost`] on a `<canvas>`.
//!
//! The page fetches the game's `Data` folder and hands each file to
//! [`WebGame::add_file`] (a browser cannot list a server's folders), then
//! calls [`WebGame::start`]. From then on `requestAnimationFrame` ticks the
//! game at its own rate ([`clock::TickClock`]), each frame is copied to the
//! canvas ([`canvas::CanvasPresenter`]), and `keydown` / `keyup` on the
//! window drive the game keys ([`input::KeyMap`]) and the input box. The
//! page's touch gamepad presses buttons through [`WebRunner::touch`], and
//! connected gamepads are polled on every frame that runs ticks
//! ([`input::gamepad_snapshot`]).
//!
//! Audio plays through Web Audio ([`audio::WebAudio`]) once the page gets a
//! key, click or touch; MIDI music waits for the SoundFont the page fetches
//! ([`WebRunner::set_soundfont`]). Text is drawn from TrueType / OpenType
//! fonts: those in the game's files, and the one the page fetches
//! ([`WebRunner::set_font`]) when the game brings none. Saves persist in `localStorage`, one
//! set of keys per game title ([`folder::WebFolder`]); speech commands
//! speak through the Web Speech API ([`speech`]). The engine's warnings go
//! to the console.
//!
//! Without files the game is the synthetic room.

pub mod audio;
pub mod canvas;
pub mod clock;
pub mod folder;
pub mod input;
pub mod speech;

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use web_sys::{
    Document, Event, Gamepad, GamepadButton, GamepadMappingType, HtmlCanvasElement, KeyboardEvent,
    Navigator, Window,
};
use wolf_core::{InputSnapshot, SeededRandom};
use wolf_host::{AssetLoader, EngineHost, GameFiles, MemoryFiles};

use crate::audio::WebAudio;
use crate::canvas::CanvasPresenter;
use crate::clock::TickClock;
use crate::folder::{LocalStorage, WebFolder};
use crate::input::{KeyMap, either, entry_key, gamepad_snapshot};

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
    /// page closes. Sets the document title to the game's. The runner it
    /// returns takes the touch gamepad's buttons and the SoundFont.
    pub fn start(self, canvas_id: &str) -> Result<WebRunner, JsValue> {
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
        // Saves are kept per game, under its title.
        let loaded_title = loaded.title.clone();
        let mut host = EngineHost::new(loaded);
        host.set_warning_sink(Box::new(audio::warn));
        let folder = WebFolder::new(files.clone(), &loaded_title);
        let folder = match LocalStorage::open() {
            Some(storage) => folder.with_store(Box::new(storage)),
            None => {
                audio::warn("no localStorage; saves last until the page closes");
                folder
            }
        };
        host.set_game_folder(Rc::new(folder));
        let web_audio = WebAudio::new(files);
        host.set_audio(Box::new(web_audio.clone()));
        host.interactive_text_input = true;
        host.use_high_res_ui();
        // A new run rolls new numbers; Date.now() is whole milliseconds.
        #[allow(clippy::cast_possible_truncation)]
        let seed = js_sys::Date::now() as u64;
        host.events.world.random = SeededRandom::new(seed);
        if self.game_step_unit {
            host.use_game_step_unit();
        }
        host.set_window_active(document.has_focus().unwrap_or(true));
        host.render();

        let shown = host.presentation();
        let mut presenter = CanvasPresenter::new(canvas, shown.width, shown.height)?;
        presenter.present(shown)?;
        presenter.canvas().focus()?;
        let runner = Rc::new(RefCell::new(Runner {
            host,
            keys: KeyMap::new(),
            clock: TickClock::new(fps),
            presenter,
            document,
            navigator: window.navigator(),
            audio: web_audio.clone(),
        }));
        listen(&window, &runner)?;
        run_frames(&window, runner.clone())?;
        Ok(WebRunner {
            runner,
            audio: web_audio,
        })
    }
}

/// The game once started, for the page: touch gamepad buttons, the SoundFont
/// and fonts.
#[wasm_bindgen]
pub struct WebRunner {
    runner: Rc<RefCell<Runner>>,
    audio: WebAudio,
}

#[wasm_bindgen]
impl WebRunner {
    /// Presses or releases the touch gamepad's `button` (`up`, `down`,
    /// `left`, `right`, `confirm`, `cancel`, `sub`, `dash`); false for a
    /// name it does not have.
    pub fn touch(&self, button: &str, pressed: bool) -> bool {
        self.audio.resume();
        self.runner.borrow_mut().keys.touch(button, pressed)
    }

    /// Plays MIDI music through the SoundFont (`.sf2`) `bytes`; a track
    /// waiting for it starts.
    pub fn set_soundfont(&self, bytes: &[u8]) {
        self.audio.set_soundfont(bytes);
    }

    /// There is no SoundFont: MIDI music is skipped, with one warning.
    pub fn no_soundfont(&self) {
        self.audio.soundfont_missing();
    }

    /// Draws text with the TrueType or OpenType font `bytes` in font `slot`
    /// (`0`: the primary font, `1..=3`: the sub-fonts `\font[n]` selects),
    /// replacing the game's own for that slot. A font that does not parse,
    /// or a slot past 3, is warned of on the console.
    pub fn set_font(&self, slot: usize, bytes: &[u8]) {
        self.runner.borrow_mut().host.set_font(slot, bytes);
    }

    /// Whether font `slot` has a font: the game's files held the family
    /// `Game.dat` names, or [`Self::set_font`] gave one.
    pub fn has_font(&self, slot: usize) -> bool {
        self.runner.borrow().host.fonts.borrow().has_font(slot)
    }
}

/// The running game and what it is shown on.
struct Runner {
    host: EngineHost,
    keys: KeyMap,
    clock: TickClock,
    presenter: CanvasPresenter,
    document: Document,
    navigator: Navigator,
    audio: WebAudio,
}

impl Runner {
    /// Runs the ticks due at `now` (a `requestAnimationFrame` timestamp)
    /// and presents the frame if any ran; MIDI music is rendered ahead
    /// every frame.
    fn frame(&mut self, now: f64) {
        let ticks = self.clock.advance(now);
        if ticks == 0 {
            self.audio.pump();
            return;
        }
        let typing = self.host.text_entry.is_some();
        self.keys.set_gamepad(poll_gamepads(&self.navigator));
        self.host.input = self.keys.snapshot();
        for _ in 0..ticks {
            self.host.step();
        }
        // An input box opened: keys held until now are let go.
        if !typing && self.host.text_entry.is_some() {
            self.keys.release_all();
        }
        self.audio.pump();
        self.host.render();
        if let Err(error) = self.presenter.present(self.host.presentation()) {
            web_sys::console::error_1(&error);
        }
    }

    /// The input box takes the presses while it is open; releases still
    /// reach the key map so no key stays held.
    fn key(&mut self, event: &KeyboardEvent, pressed: bool) {
        if pressed {
            self.audio.resume();
        }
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

/// The game keys held on the connected gamepads with the standard mapping;
/// other mappings and `getGamepads()` errors (a page the permissions policy
/// denies gamepads) hold none.
fn poll_gamepads(navigator: &Navigator) -> InputSnapshot {
    let Ok(pads) = navigator.get_gamepads() else {
        return InputSnapshot::default();
    };
    pads.iter()
        .filter_map(|pad| pad.dyn_into::<Gamepad>().ok())
        .filter(|pad| pad.connected() && pad.mapping() == GamepadMappingType::Standard)
        .map(|pad| {
            let buttons: Vec<bool> = pad
                .buttons()
                .iter()
                .map(|button| {
                    button
                        .dyn_into::<GamepadButton>()
                        .is_ok_and(|button| button.pressed())
                })
                .collect();
            let axes: Vec<f64> = pad
                .axes()
                .iter()
                .map(|axis| axis.as_f64().unwrap_or(0.0))
                .collect();
            gamepad_snapshot(&buttons, &axes)
        })
        .fold(InputSnapshot::default(), either)
}

/// Attaches the keyboard, gesture and focus listeners to `window`. They live as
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
    // Browsers let audio start on these gestures only (`keydown` above too).
    for name in ["pointerdown", "pointerup", "touchend", "click"] {
        let audio = runner.borrow().audio.clone();
        let listener = Closure::<dyn FnMut(Event)>::new(move |_: Event| audio.resume());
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
        // Command 175 ended the game: no further frames.
        if runner.borrow().host.should_exit {
            return;
        }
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
