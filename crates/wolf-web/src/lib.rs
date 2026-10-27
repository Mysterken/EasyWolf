// crates/wolf-web/src/lib.rs
//! `EasyWolf` in the browser: the shared [`EngineHost`] on a `<canvas>`.
//!
//! The page fetches the game's `Data` folder and hands each file to
//! [`WebGame::add_file`] (a browser cannot list a server's folders), then
//! calls [`WebGame::start`]. From then on `requestAnimationFrame` ticks the
//! game at its own rate ([`clock::TickClock`]), each frame is copied to the
//! canvas ([`canvas::CanvasPresenter`]), and `keydown` / `keyup` on the
//! window drive the game keys ([`input::KeyMap`]) and the input box. While
//! the input box is open a hidden `<input>` takes the focus, so IME
//! composition works and touch screens raise their on-screen keyboard
//! ([`input::input_event_edit`]). The page's touch gamepad presses buttons through [`WebRunner::touch`], and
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
    CompositionEvent, Document, Event, Gamepad, GamepadButton, GamepadMappingType,
    HtmlCanvasElement, HtmlInputElement, InputEvent, KeyboardEvent, Navigator, PointerEvent,
    Window,
};
use wolf_core::{InputSnapshot, SeededRandom, StepUnit};
use wolf_host::{AssetLoader, EngineHost, EntryKey, GameFiles, MemoryFiles};

use crate::audio::WebAudio;
use crate::canvas::CanvasPresenter;
use crate::clock::TickClock;
use crate::folder::{LocalStorage, WebFolder};
use crate::input::{
    KeyMap, composition_end_edit, either, entry_key, gamepad_snapshot, input_event_edit,
    screen_point,
};

/// The game before it starts: the `Data` folder as the page fetched it.
#[wasm_bindgen]
#[derive(Debug, Default)]
pub struct WebGame {
    files: MemoryFiles,
    whole_tile_step: bool,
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

    /// Debug override: moves the characters whole tiles instead of in the
    /// game's own unit (half tiles in the Sample Game), as the
    /// desktop's `EASYWOLF_WHOLE_TILE_STEP=1` does.
    pub fn use_whole_tile_step(&mut self) {
        self.whole_tile_step = true;
    }

    /// Boots the game on `<canvas id="{canvas_id}">` and runs it until the
    /// page closes. Sets the document title to the game's. The runner it
    /// returns takes the touch gamepad's buttons and the SoundFont.
    pub fn start(mut self, canvas_id: &str) -> Result<WebRunner, JsValue> {
        let window = web_sys::window().ok_or("no window")?;
        let document = window.document().ok_or("no document")?;
        let canvas: HtmlCanvasElement = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| format!("no element #{canvas_id}"))?
            .dyn_into()?;

        let files = self.game_files();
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
        if self.whole_tile_step {
            host.events.step_unit = StepUnit::Whole;
        }
        host.set_window_active(document.has_focus().unwrap_or(true));
        host.render();

        let shown = host.presentation();
        let mut presenter = CanvasPresenter::new(canvas, shown.width, shown.height)?;
        presenter.present(shown)?;
        presenter.canvas().focus()?;
        let ime_input = ime_input(&document)?;
        let runner = Rc::new(RefCell::new(Runner {
            host,
            keys: KeyMap::new(),
            clock: TickClock::new(fps),
            presenter,
            document,
            ime_input,
            composing: false,
            just_composed: false,
            entry_open: false,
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

impl WebGame {
    /// The files the page added, with each `.wolf` archive among them
    /// mounted ([`wolf_host::open_memory_files`]); `None` without files.
    fn game_files(&mut self) -> Option<Rc<dyn GameFiles>> {
        let files = std::mem::take(&mut self.files);
        (!files.is_empty()).then(|| wolf_host::open_memory_files(files))
    }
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

    /// Applies a touch button of the input box (`submit`, `cancel`,
    /// `backspace`), which a touch screen's keyboard may lack; false for a
    /// name it does not have.
    pub fn text_entry_action(&self, action: &str) -> bool {
        let key = match action {
            "submit" => EntryKey::Submit,
            "cancel" => EntryKey::Cancel,
            "backspace" => EntryKey::Backspace,
            _ => return false,
        };
        self.audio.resume();
        self.runner.borrow_mut().host.text_entry_key(key);
        true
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

/// A zero-width space the hidden `<input>` always holds while it has the
/// focus. A soft keyboard on Android drops Backspace (no event at all) on an
/// empty field; with the sentinel in it the deletion is seen as an `input`
/// event that leaves the field empty.
const IME_SENTINEL: &str = "\u{200B}";

/// The running game and what it is shown on.
struct Runner {
    host: EngineHost,
    keys: KeyMap,
    clock: TickClock,
    presenter: CanvasPresenter,
    document: Document,
    /// The hidden `<input>` that has the focus while the input box is open.
    ime_input: HtmlInputElement,
    /// An IME composition is in flight in `ime_input`.
    composing: bool,
    /// `compositionend` just committed its text: Safari fires one more
    /// `input` for it, which must not type the text a second time. Cleared by
    /// that `input`, or at the next frame for browsers that fire none.
    just_composed: bool,
    /// The page shows the input box as open (see [`Self::sync_text_entry`]).
    entry_open: bool,
    navigator: Navigator,
    audio: WebAudio,
}

impl Runner {
    /// Runs the ticks due at `now` (a `requestAnimationFrame` timestamp)
    /// and presents the frame if any ran; MIDI music is rendered ahead
    /// every frame.
    fn frame(&mut self, now: f64) {
        // Safari's trailing `input` arrives within the `compositionend` task.
        self.just_composed = false;
        // A key or touch button may have closed the box since the last frame.
        self.sync_text_entry();
        let ticks = self.clock.advance(now);
        if ticks == 0 {
            self.audio.pump();
            return;
        }
        self.keys.set_gamepad(poll_gamepads(&self.navigator));
        self.host.input = self.keys.snapshot();
        for _ in 0..ticks {
            self.host.step();
        }
        // A click made between frames has now been seen by a tick.
        self.keys.end_frame();
        self.sync_text_entry();
        self.audio.pump();
        self.host.render();
        if let Err(error) = self.presenter.present(self.host.presentation()) {
            web_sys::console::error_1(&error);
        }
    }

    /// Moves the page along with the input box. Opened: keys held until now
    /// are let go, the touch gamepad gives way to the box's buttons, and the
    /// hidden `<input>` takes the focus (which raises a touch screen's
    /// keyboard). Closed: the canvas has the focus again.
    fn sync_text_entry(&mut self) {
        let open = self.host.text_entry.is_some();
        if open == self.entry_open {
            return;
        }
        self.entry_open = open;
        self.composing = false;
        self.just_composed = false;
        self.ime_input.set_value(IME_SENTINEL);
        let root = self.document.document_element();
        if open {
            self.keys.release_all();
            if let Some(root) = root {
                let _ = root.set_attribute("data-text-entry", "");
            }
            let _ = self.ime_input.focus();
        } else {
            if let Some(root) = root {
                let _ = root.remove_attribute("data-text-entry");
            }
            let _ = self.ime_input.blur();
            let _ = self.presenter.canvas().focus();
        }
    }

    /// The mouse, pen or finger on the canvas: where it is on the game's
    /// screen and which buttons it holds. The box and the touch gamepad are
    /// not the canvas, so they never reach here.
    fn pointer(&mut self, event: &PointerEvent) {
        let canvas = self.presenter.canvas();
        let rect = canvas.get_bounding_client_rect();
        let screen = (self.host.framebuffer.width, self.host.framebuffer.height);
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let rect = (rect.left(), rect.top(), rect.width(), rect.height());
        if let Some(point) = screen_point(client, rect, screen) {
            self.keys.set_pointer(point, event.buttons());
        }
    }

    /// The input box takes the presses while it is open; releases still
    /// reach the key map so no key stays held. A press the IME is working on
    /// is left to it: its text arrives with `compositionend`.
    fn key(&mut self, event: &KeyboardEvent, pressed: bool) {
        if pressed {
            self.audio.resume();
        }
        let typing = pressed && self.host.text_entry.is_some();
        if typing && (event.is_composing() || event.key() == "Process") {
            return;
        }
        let bound = if typing {
            let edit = entry_key(&event.key(), event.repeat());
            let used = edit.is_some();
            if let Some(edit) = edit {
                self.host.text_entry_key(edit);
            }
            used
        } else {
            self.keys.handle(&event.code(), pressed)
        };
        // The hidden `<input>` has the focus while typing; the key must not
        // reach it as well, or `input` would type it a second time.
        if bound && (typing || self.owns_keys()) {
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
    // The pointer is the canvas's; a right click is the game's, not the
    // page's menu.
    let canvas = runner.borrow().presenter.canvas().clone();
    for name in ["pointerdown", "pointermove", "pointerup", "pointercancel"] {
        let runner = runner.clone();
        let listener = Closure::<dyn FnMut(PointerEvent)>::new(move |event: PointerEvent| {
            runner.borrow_mut().pointer(&event);
        });
        canvas.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    let menu = Closure::<dyn FnMut(Event)>::new(|event: Event| event.prevent_default());
    canvas.add_event_listener_with_callback("contextmenu", menu.as_ref().unchecked_ref())?;
    menu.forget();
    listen_ime(&runner.borrow().ime_input, runner)?;
    for (name, focused) in [("focus", true), ("blur", false)] {
        let runner = runner.clone();
        let listener = Closure::<dyn FnMut()>::new(move || runner.borrow_mut().focus(focused));
        window.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    Ok(())
}

/// The hidden `<input id="wolf-ime-input">` of the page, or one made here.
/// It must be rendered (not `display: none`) for touch screens to raise their
/// keyboard for it, so it is only made invisible.
fn ime_input(document: &Document) -> Result<HtmlInputElement, JsValue> {
    if let Some(found) = document.get_element_by_id("wolf-ime-input") {
        return Ok(found.dyn_into()?);
    }
    let input: HtmlInputElement = document.create_element("input")?.dyn_into()?;
    input.set_id("wolf-ime-input");
    input.set_type("text");
    for (name, value) in [
        ("autocomplete", "off"),
        ("autocorrect", "off"),
        ("autocapitalize", "off"),
        ("spellcheck", "false"),
        ("enterkeyhint", "done"),
        ("aria-hidden", "true"),
        ("tabindex", "-1"),
        (
            "style",
            "position:fixed;left:0;bottom:0;width:1px;height:1px;opacity:0;\
             pointer-events:none;border:0;padding:0;font-size:16px",
        ),
    ] {
        input.set_attribute(name, value)?;
    }
    document.body().ok_or("no body")?.append_child(&input)?;
    Ok(input)
}

/// Attaches the composition and `input` listeners of the hidden `<input>`:
/// what an IME or a touch screen's keyboard types reaches the input box
/// there. A listener that finds the runner busy (the focus moved inside a
/// frame) skips its event.
fn listen_ime(input: &HtmlInputElement, runner: &Rc<RefCell<Runner>>) -> Result<(), JsValue> {
    let state = runner.clone();
    let start = Closure::<dyn FnMut(CompositionEvent)>::new(move |_: CompositionEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = true;
        }
    });
    input.add_event_listener_with_callback("compositionstart", start.as_ref().unchecked_ref())?;
    start.forget();

    let state = runner.clone();
    let end = Closure::<dyn FnMut(CompositionEvent)>::new(move |event: CompositionEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = false;
            if let Some(edit) = composition_end_edit(event.data().as_deref()) {
                runner.host.text_entry_key(edit);
            }
            runner.just_composed = true;
            runner.ime_input.set_value(IME_SENTINEL);
        }
    });
    input.add_event_listener_with_callback("compositionend", end.as_ref().unchecked_ref())?;
    end.forget();

    let state = runner.clone();
    let typed = Closure::<dyn FnMut(InputEvent)>::new(move |event: InputEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            if runner.just_composed {
                runner.just_composed = false;
                runner.ime_input.set_value(IME_SENTINEL);
                return;
            }
            // The sentinel is gone: the soft Backspace deleted it.
            if !runner.composing && runner.ime_input.value().is_empty() {
                runner.host.text_entry_key(EntryKey::Backspace);
                runner.ime_input.set_value(IME_SENTINEL);
                return;
            }
            let edit = input_event_edit(
                &event.input_type(),
                event.data().as_deref(),
                runner.composing,
            );
            if let Some(edit) = edit {
                runner.host.text_entry_key(edit);
            }
            // While composing the IME owns the text; clearing it would end it.
            if !runner.composing {
                runner.ime_input.set_value(IME_SENTINEL);
            }
        }
    });
    input.add_event_listener_with_callback("input", typed.as_ref().unchecked_ref())?;
    typed.forget();

    let state = runner.clone();
    let blurred = Closure::<dyn FnMut()>::new(move || {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = false;
            runner.ime_input.set_value(IME_SENTINEL);
        }
    });
    input.add_event_listener_with_callback("blur", blurred.as_ref().unchecked_ref())?;
    blurred.forget();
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn no_files_leave_the_game_synthetic() {
        assert!(WebGame::new().game_files().is_none());
    }

    #[test]
    fn loose_files_are_served_as_added() {
        let mut game = WebGame::new();
        game.add_file(r"BasicData\Game.dat", vec![1, 2]);
        let files = game.game_files().expect("files");
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1, 2]));
    }

    /// a Wolf game ships `Data/SE.wolf` (`.targets/mayoroba`, not checked in).
    /// Skipped when absent.
    #[test]
    fn a_dropped_wolf_archive_is_mounted_below_the_loose_files() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/mayoroba/Data/SE.wolf");
        let Ok(archive) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        let sound = "SE/BGS_Amusementpark_Outside.ogg";
        let mut game = WebGame::new();
        game.add_file("BasicData/Game.dat", vec![1]);
        game.add_file("SE.wolf", archive);
        let files = game.game_files().expect("files");
        assert!(
            files
                .read(sound)
                .expect("from SE.wolf")
                .starts_with(b"OggS")
        );
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1]));
        assert_eq!(files.read("SE/NoSuchSound.ogg"), None);
    }
}
