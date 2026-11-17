//! `EasyWolf` in the browser: the shared [`EngineHost`] on a `<canvas>`.
//!
//! The page fetches the game's `Data` folder and hands each file to
//! [`WebGame::add_file`] (a browser cannot list a server's folders), then
//! calls [`WebGame::start`]. From then on `requestAnimationFrame` ticks the
//! game at its own rate ([`clock::TickClock`]), each frame is copied to the
//! canvas ([`presenter::Presenter`]: WebGL2, else [`canvas::CanvasPresenter`]), and `keydown` / `keyup` on the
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
//! A game need not be on a server: [`WebGame::load_zip`] and
//! [`WebGame::load_entries`] take a dropped `.zip` archive or folder in any
//! layout ([`sideload`]), and [`WebRunner::stop`] ends a running game so
//! another can start on the same page.
//!
//! Without files the game is the synthetic room.

// The workspace level is `deny`; this crate has no exception and `forbid` keeps it that way.
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(missing_docs))]

// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[cfg(test)]
#[path = "../../../test_support/fixtures.rs"]
mod fixtures;

pub mod audio;
pub mod canvas;
pub mod clock;
pub mod diagnostics;
pub mod folder;
pub mod input;
pub mod listeners;
pub mod logger;
pub mod overlay;
pub mod platform;
pub mod preferences;
pub mod presenter;
pub mod sideload;
pub mod speech;
pub mod streaming;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use wasm_bindgen::prelude::*;
use web_sys::{
    CompositionEvent, Document, Event, EventTarget, Gamepad, GamepadButton, GamepadMappingType,
    HtmlCanvasElement, HtmlInputElement, InputEvent, KeyboardEvent, Navigator, PointerEvent,
    WheelEvent, Window,
};
use wolf_core::{InputSnapshot, SeededRandom, StepUnit};
use wolf_host::{
    AssetLoader, ContainerRegistry, EngineHost, EntryKey, GameFiles, HudMode, MemoryFiles,
    SettingsSession,
};

use crate::audio::WebAudio;
use crate::clock::TickClock;
use crate::folder::{LocalStorage, SaveStore, WebFolder};
use crate::input::{
    KeyMap, button_bit, composition_end_edit, either, entry_key, gamepad_settings_nav,
    gamepad_snapshot, hud_key, input_event_edit, is_fast_forward_key, is_no_clip_key,
    mapped_point_extended,
};
use crate::listeners::Listeners;
use crate::overlay::OverlayCanvas;
use crate::platform::{TAP_VIBRATION_MS, WakeLock, vibrate};
use crate::preferences::{
    PadLook, is_settings_toggle, load_settings, save_settings, settings_nav, wants_buzz,
};
use crate::presenter::{Presenter, extend_aspect};
use crate::sideload::{SideloadError, Sideloaded};
use crate::streaming::{
    ArchiveSaturator, GuardAction, PersistentCache, PrefetchTrigger, Remote, StreamingSource,
    TransferGuard,
};
use wolf_host::streaming::StreamingVfs;
use wolf_render::{HudKey, StreamProgress, StreamState};

/// Makes `registry` try the platform's archive parameters plus those of the `keys.toml` text
/// `cfg`, replacing what an earlier call gave (an empty `cfg` leaves the platform's alone).
///
/// # Errors
///
/// `cfg` is not in the format: the message names a line and a field, never the bytes written.
fn apply_archive_keys(registry: &ContainerRegistry, cfg: &str) -> Result<(), String> {
    let overlay = wolf_parsers::ArchiveKeyConfig::from_str(cfg).map_err(|why| why.to_string())?;
    let mut config = wolf_parsers::ArchiveKeyConfig::platform_default();
    config.merge(overlay);
    registry.set_archive_keys(config);
    Ok(())
}

/// The game before it starts: the `Data` folder as the page fetched or was
/// given it.
#[wasm_bindgen]
#[derive(Debug, Default)]
pub struct WebGame {
    files: MemoryFiles,
    /// The game of [`Self::load_zip`] or [`Self::load_entries`], its `.wolf`
    /// archives mounted; it replaces `files`.
    dropped: Option<Rc<dyn GameFiles>>,
    /// The files in `dropped`.
    dropped_count: usize,
    /// The files of a dropped game, kept to open its archives again when the
    /// player gives the game passphrase of one ([`Self::set_game_passphrase`]).
    dropped_base: Option<Rc<MemoryFiles>>,
    /// Fonts beside the dropped game's `Data` folder.
    fonts: Vec<Vec<u8>>,
    icon: Option<Vec<u8>>,
    title: Option<String>,
    whole_tile_step: bool,
    /// The archive the game is streamed from ([`stream_game`]); its
    /// scenes are fetched ahead as the game runs.
    streaming: Option<StreamingSource>,
    /// [`Self::download_all`] was asked for before the game started.
    download_all: bool,
    /// The container formats the game's files are read from.
    registry: Rc<ContainerRegistry>,
}

/// Opens the ZIP archive at `url`, `total_archive_size` bytes long, as a game
/// to stream: reads the archive's index, fetches what the game boots from
/// ([`streaming::hydrate_tier1_boot`]) and returns it for
/// [`WebGame::start`], which then fetches each scene's files ahead of the
/// player ([`streaming::prefetch_scene_dependencies`]). The server must
/// answer `Range` requests.
///
/// What is fetched here is what the game starts on without stand-ins: the
/// game's `.wolf` archives, whole, which are then read in memory; the
/// core data files, the start map and the images it is drawn with
/// ([`streaming::hydrate_tier1_boot`]). A transfer to a map not fetched yet
/// holds the game still until the map arrives ([`streaming::TransferGuard`]).
///
/// What is fetched is kept in the browser's cache ([`streaming::PersistentCache`]),
/// named after `url` and the archive's size: the next visit to the same
/// archive starts from it, without a request for what it holds. The caller
/// must know the size without asking the server for it to start offline.
///
/// # Errors
///
/// The size is not one, a request fails, or the archive cannot be read.
#[wasm_bindgen]
pub async fn stream_game(url: String, total_archive_size: f64) -> Result<WebGame, JsValue> {
    stream_game_with(url, total_archive_size, Rc::default()).await
}

/// [`stream_game`] reading the container formats of `registry`.
///
/// # Errors
///
/// As [`stream_game`].
pub async fn stream_game_with(
    url: String,
    total_archive_size: f64,
    registry: Rc<ContainerRegistry>,
) -> Result<WebGame, JsValue> {
    let size = streaming::archive_size(total_archive_size).map_err(|e| JsValue::from_str(&e))?;
    let remote = Remote {
        cache: PersistentCache::open(&url, size).await,
        url,
    };
    let index =
        Rc::new(streaming::fetch_archive_index(&remote.url, size, remote.cache.as_ref()).await?);
    // So that the next visit can open the cache of this size without asking
    // the server for it.
    streaming::store_archive_size(&remote.url, size);
    let vfs = Rc::new(StreamingVfs::new(Some((*index).clone())));
    streaming::hydrate_tier1_boot(&remote, &index, &vfs, &registry).await?;
    let fonts = streaming::boot_font_paths(&index)
        .iter()
        .filter_map(|path| vfs.read(path))
        .collect();
    // A game packaged in `.wolf` archives has them fetched whole above; they
    // are read in memory, below the loose entries still to come.
    let files: Rc<dyn GameFiles> = wolf_host::mount_archives_with(vfs.clone(), &registry);
    Ok(WebGame {
        fonts,
        dropped_count: index.paths().count(),
        title: game_title_of(files.as_ref()),
        dropped: Some(files),
        streaming: Some(StreamingSource {
            remote,
            index,
            vfs,
            backoff: Rc::default(),
            urgent: streaming::UrgentFetches::default(),
        }),
        registry,
        ..WebGame::default()
    })
}

/// The size of the archive at `url` that an earlier [`stream_game`] stored in
/// `localStorage`, for a page that cannot ask the server for it (it is
/// offline, or the server does not answer): the game then starts from the
/// browser's cache. `None` when no visit stored one.
#[wasm_bindgen]
pub fn stored_archive_size(url: &str) -> Option<f64> {
    #[allow(clippy::cast_precision_loss)]
    streaming::stored_archive_size(url).map(|size| size as f64)
}

#[wasm_bindgen]
impl WebGame {
    #[wasm_bindgen(constructor)]
    /// Creates the handle with default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the game has MIDI music (`.mid` / `.midi`) and so needs a
    /// SoundFont. A streamed game says by the files of its archive; the
    /// files of any other game are not told apart, so it is taken to have
    /// some. Call it before [`Self::start`], which takes the game.
    pub fn has_midi_tracks(&self) -> bool {
        self.streaming
            .as_ref()
            .is_none_or(|source| source.index.has_midi_tracks())
    }

    /// Adds the file at `path` of the `Data` folder (relative to it, such
    /// as `MapData/SampleMapA.mps`). Ignored once a game was dropped
    /// ([`Self::load_zip`]).
    pub fn add_file(&mut self, path: &str, bytes: Vec<u8>) {
        if self.dropped.is_none() {
            self.files.insert(path, bytes);
        }
    }

    /// The files added so far, or those of the dropped game.
    #[wasm_bindgen(getter)]
    pub fn file_count(&self) -> usize {
        if self.dropped.is_some() {
            self.dropped_count
        } else {
            self.files.len()
        }
    }

    /// Takes the game from the ZIP archive `zip_bytes`, replacing any files
    /// added before: it may hold the `Data` folder anywhere in its tree, or a
    /// `Data.wolf` (see [`sideload::find_data_root`]). Fonts beside the
    /// `Data` folder and the game's icon are taken too. Returns the number
    /// of files of the `Data` folder.
    ///
    /// # Errors
    ///
    /// The archive cannot be read: it is not a ZIP, is damaged, encrypted or
    /// ZIP64.
    pub fn load_zip(&mut self, zip_bytes: &[u8]) -> Result<u32, JsValue> {
        self.take_zip(zip_bytes)
            .map_err(|error| JsValue::from_str(&error.to_string()))
    }

    /// Takes the game from the files of a dropped folder: `paths[i]` (`/` or
    /// `\` separated, from the folder dropped or above it) names the file
    /// `payloads[i]` holds. The payloads are `Uint8Array`s, as wasm-bindgen
    /// takes no nested `Vec<Vec<u8>>`. The `Data` folder is found as in
    /// [`Self::load_zip`], and the files replace those added before.
    /// Returns the number of files of the `Data` folder.
    ///
    /// # Errors
    ///
    /// `paths` and `payloads` differ in length, or hold no files.
    pub fn load_entries(
        &mut self,
        paths: Vec<String>,
        payloads: Vec<js_sys::Uint8Array>,
    ) -> Result<u32, JsValue> {
        let payloads = payloads.iter().map(js_sys::Uint8Array::to_vec).collect();
        self.take_entries(paths, payloads)
            .map_err(|error| JsValue::from_str(&error.to_string()))
    }

    /// Which of the files of a dropped folder to read: the indices into
    /// `paths` of those a game uses ([`sideload::needed_entries`]), so that
    /// the rest of a large folder is never read. Empty when the folder holds
    /// no WOLF game.
    pub fn needed_entries(paths: Vec<String>) -> Vec<u32> {
        sideload::needed_entries(&paths)
            .into_iter()
            .filter_map(|index| u32::try_from(index).ok())
            .collect()
    }

    /// Why the game is not played, when it is not: the text to show the
    /// player. `None` when nothing stands in the way (or before a game was
    /// dropped).
    pub fn refusal(&self) -> Option<String> {
        wolf_host::refusal_of(self.dropped.as_deref()?).map(|refusal| refusal.to_string())
    }

    /// Whether the player could play the game by giving the game passphrase its creator
    /// chose for its archives ([`Self::set_game_passphrase`]).
    pub fn needs_key(&self) -> bool {
        self.dropped
            .as_deref()
            .and_then(wolf_host::refusal_of)
            .is_some_and(wolf_host::Refusal::wants_key)
    }

    /// Gives the game passphrase of the game, in hexadecimal, and opens the
    /// game again with it. The game passphrase is kept for this page only.
    ///
    /// # Errors
    ///
    /// `key` is no hexadecimal.
    pub fn set_game_passphrase(&mut self, key: &str) -> Result<(), JsValue> {
        let key = wolf_host::parse_game_passphrase(key).map_err(|why| JsValue::from_str(&why))?;
        self.registry.set_game_passphrase(Some(key));
        self.reopen_archives();
        Ok(())
    }

    /// Gives the archive parameters of a `keys.toml` the player keeps (its text, see
    /// `wolf_parsers::ArchiveKeyConfig`), and opens the game again with them. They add to the
    /// built-in ones; calling this again replaces what an earlier call gave, and an empty
    /// text clears it. They are kept for this page only: the page decides what to store.
    ///
    /// # Errors
    ///
    /// `cfg` is not in the format; the message names a line and a field, never what was written.
    pub fn set_archive_keys(&mut self, cfg: &str) -> Result<(), JsValue> {
        apply_archive_keys(&self.registry, cfg).map_err(|why| JsValue::from_str(&why))?;
        self.reopen_archives();
        Ok(())
    }

    /// Mounts the archives of the dropped or streamed game again, so that a game passphrase or
    /// archive parameters given after the drop are tried on them.
    fn reopen_archives(&mut self) {
        if let Some(base) = &self.dropped_base {
            let mounted = wolf_host::open_shared_memory_files_with(base.clone(), &self.registry);
            self.title = game_title_of(mounted.as_ref());
            self.dropped = Some(mounted);
        } else if let Some(source) = &self.streaming {
            self.dropped = Some(wolf_host::mount_archives_with(
                source.vfs.clone(),
                &self.registry,
            ));
        }
    }

    /// Why a dropped folder's files cannot be played, from their names alone
    /// ([`sideload::refusal_for_paths`]); `None` when they can be tried.
    pub fn drop_refusal(paths: Vec<String>) -> Option<String> {
        sideload::refusal_for_paths(&paths).map(|refusal| refusal.to_string())
    }

    /// The title `Game.dat` of the dropped game gives; `None` before a
    /// game was dropped, or when what was dropped holds no readable
    /// `Game.dat` (it is not a WOLF game).
    pub fn title(&self) -> Option<String> {
        self.title.clone()
    }

    /// Whether what was loaded is a WOLF game: it holds a readable `Game.dat`,
    /// whatever its title (a game may leave it empty, and [`Self::title`] is then
    /// the editor's name).
    pub fn has_game(&self) -> bool {
        self.dropped.as_deref().is_some_and(wolf_host::has_game_dat)
            || wolf_host::has_game_dat(&self.files)
    }

    /// The dropped game's icon: the bytes of an `icon.png` (a PNG) or of the
    /// icon inside `Game.exe` (an `.ico`), for the page's favicon; `None`
    /// when it has none.
    pub fn icon(&self) -> Option<Vec<u8>> {
        self.icon.clone()
    }

    /// Debug override: moves the characters whole tiles instead of in the
    /// game's own unit (half tiles in the Sample Game), as the
    /// desktop's `EASYWOLF_WHOLE_TILE_STEP=1` does.
    pub fn use_whole_tile_step(&mut self) {
        self.whole_tile_step = true;
    }

    /// Sets the developer-tools console log filter from script, as
    /// [`logger::set_log_filter`] does: `"vm,var,xfer"`, `"trace"`,
    /// `"wolf_vm=debug"`. The page's `?log=` and `EASYWOLF_LOG` otherwise
    /// give it at [`Self::start`].
    pub fn set_log_filter(&mut self, filter: &str) {
        logger::set_log_filter(filter);
    }

    /// Has the streamed archive downloaded in full, as fast as the link
    /// allows, as soon as the game starts ([`WebRunner::download_all`]); no
    /// effect on a game that is not streamed.
    pub fn download_all(&mut self) {
        self.download_all = true;
    }

    /// Boots the game on `<canvas id="{canvas_id}">` and runs it until the
    /// page closes. Sets the document title to the game's. The runner it
    /// returns takes the touch gamepad's buttons and the SoundFont.
    pub fn start(mut self, canvas_id: &str) -> Result<WebRunner, JsValue> {
        logger::init_from_page();
        diagnostics::install_panic_hook();
        let window = web_sys::window().ok_or("no window")?;
        let document = window.document().ok_or("no document")?;
        let canvas: HtmlCanvasElement = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| format!("no element #{canvas_id}"))?
            .dyn_into()?;

        // A game dropped on the page comes with the gesture of the drop.
        let dropped = self.dropped.is_some();
        let files = self.game_files();
        let streaming = self.streaming.take();
        let fonts = std::mem::take(&mut self.fonts);
        let loaded = AssetLoader::load_from(files.clone());
        if let Some(refusal) = loaded.refusal {
            return Err(JsValue::from_str(&refusal.to_string()));
        }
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
        wolf_host::crash_report::set_game(Some(loaded.title.clone()));
        let fps = loaded.fps;
        // Saves are kept per game, under its title.
        let loaded_title = loaded.title.clone();
        let mut host = EngineHost::new(loaded);
        host.set_clock(Rc::new(WebClock));
        host.set_warning_sink(Box::new(audio::warn));
        host.add_game_fonts(fonts);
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
        if dropped {
            // The page's drop handler is the last gesture; the context made
            // after it would otherwise wait for the next click.
            web_audio.resume();
        }
        // The player's settings: the volumes sit in front of the audio, the rest follow below.
        let storage = LocalStorage::open();
        let mut session = SettingsSession::new(load_settings(
            storage.as_ref().map(|storage| storage as &dyn SaveStore),
        ));
        // A keyboard may be behind the page: the header of the modal hints at its Back key.
        session.set_show_key_hints(true);
        // The page's color scheme, for a player whose theme mode is "System".
        session.set_system_light(
            web_sys::window()
                .and_then(|window| window.match_media("(prefers-color-scheme: light)").ok())
                .flatten()
                .map(|query| query.matches()),
        );
        // A page whose main pointer is a mouse sits on a desktop's screen, which is not a phone's
        // however many pixels it has; a touch screen keeps the guess from the window.
        let touch_first = window
            .match_media("(pointer: coarse)")
            .ok()
            .flatten()
            .is_some_and(|query| query.matches());
        if !touch_first {
            wolf_host::slint_overlay::set_ui_preset(wolf_host::slint_overlay::UiPreset::Desktop);
        }
        host.set_audio(session.wrap_audio(Box::new(web_audio.clone())));
        host.interactive_text_input = true;
        // Only a finger makes a tap, so a mouse never reaches the assist.
        host.tap_assist = true;
        // Swipes and taps on a script screen waiting for the basic keys.
        host.touch_navigation = true;
        // A tap selects the item under the finger and a second tap confirms; a drag moves the
        // selection with the finger. On in the browser; not persisted yet (P4 will).
        host.probe_taps = true;
        // The player's choices of tap switches and the like replace the defaults above.
        session.sync_host(&mut host, false);
        host.use_high_res_ui();
        // A new run rolls new numbers; Date.now() is whole milliseconds.
        #[allow(clippy::cast_possible_truncation)]
        let seed = js_sys::Date::now() as u64;
        host.events.world.set_random(SeededRandom::new(seed));
        if self.whole_tile_step {
            host.events.step_unit = StepUnit::Whole;
        }
        host.set_window_active(document.has_focus().unwrap_or(true));
        host.render();

        let shown = host.presentation();
        let mut presenter = Presenter::new(canvas, shown.width, shown.height)?;
        presenter.present(shown)?;
        presenter.canvas().focus()?;
        let overlay = OverlayCanvas::new(&document, presenter.canvas())?;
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
            saturator: streaming.clone().map(ArchiveSaturator::start),
            streaming,
            prefetch: PrefetchTrigger::default(),
            transfer_guard: TransferGuard::default(),
            wake_lock: WakeLock::default(),
            frames: 0,
            session,
            storage,
            overlay,
            modal_pointers: HashSet::new(),
            modal_pad: None,
            panel_pointers: HashMap::new(),
            overlay_dirty: true,
            no_clip_held: false,
            fast_forward_held: false,
            pad_look: None,
            title: loaded_title.clone(),
            title_shown: loaded_title.clone(),
        }));
        runner.borrow_mut().apply_settings();
        runner.borrow().wake_lock.request();
        if self.download_all {
            runner.borrow().download_all();
        }
        let mut listeners = Listeners::default();
        listen(&window, &runner, &mut listeners)?;
        let frames = run_frames(&window, runner.clone())?;
        Ok(WebRunner {
            runner,
            audio: web_audio,
            listeners,
            frames,
            stopped: false,
        })
    }
}

/// The game once started, for the page: touch gamepad buttons, the SoundFont
/// and fonts.
#[wasm_bindgen]
pub struct WebRunner {
    runner: Rc<RefCell<Runner>>,
    audio: WebAudio,
    listeners: Listeners,
    frames: FrameLoop,
    stopped: bool,
}

impl WebGame {
    /// A game that reads the container formats of `registry`; [`Self::new`]
    /// reads the built-in ones ([`ContainerRegistry::builtin`]).
    pub fn with_registry(registry: ContainerRegistry) -> Self {
        Self {
            registry: Rc::new(registry),
            ..Self::default()
        }
    }

    /// The dropped game, else the files the page added, with each `.wolf`
    /// archive among them mounted ([`wolf_host::open_memory_files`]); `None`
    /// without files.
    fn game_files(&mut self) -> Option<Rc<dyn GameFiles>> {
        if let Some(dropped) = self.dropped.take() {
            return Some(dropped);
        }
        let files = std::mem::take(&mut self.files);
        (!files.is_empty()).then(|| wolf_host::open_memory_files_with(files, &self.registry))
    }

    fn take_zip(&mut self, zip_bytes: &[u8]) -> Result<u32, SideloadError> {
        let loaded = sideload::load_archive(zip_bytes)?;
        Ok(self.take_dropped(loaded))
    }

    fn take_entries(
        &mut self,
        paths: Vec<String>,
        payloads: Vec<Vec<u8>>,
    ) -> Result<u32, SideloadError> {
        if paths.len() != payloads.len() {
            return Err(SideloadError::new(format!(
                "{} paths for {} files",
                paths.len(),
                payloads.len()
            )));
        }
        let loaded = sideload::ingest(paths.into_iter().zip(payloads), Ok)?;
        Ok(self.take_dropped(loaded))
    }

    /// Makes `loaded` the game; returns its file count.
    fn take_dropped(&mut self, loaded: Sideloaded) -> u32 {
        let Sideloaded { files, fonts, icon } = loaded;
        self.dropped_count = files.len();
        let base = Rc::new(files);
        let mounted = wolf_host::open_shared_memory_files_with(base.clone(), &self.registry);
        self.title = game_title_of(mounted.as_ref());
        self.dropped = Some(mounted);
        self.dropped_base = Some(base);
        self.files = MemoryFiles::new();
        self.fonts = fonts;
        self.icon = icon;
        u32::try_from(self.dropped_count).unwrap_or(u32::MAX)
    }
}

#[wasm_bindgen]
impl WebRunner {
    /// Presses or releases the touch gamepad's `button` (`up`, `down`,
    /// `left`, `right`, `confirm`, `cancel`, `sub`, `dash`); false for a
    /// name it does not have.
    pub fn touch(&self, button: &str, pressed: bool) -> bool {
        self.audio.resume();
        let mut runner = self.runner.borrow_mut();
        let known = runner.keys.touch(button, pressed);
        if known && pressed {
            vibrate(&runner.navigator, TAP_VIBRATION_MS);
        }
        known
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

    /// How much of the streamed archive is stored, in percent (`0..=100`),
    /// or -1 when the game is not streamed.
    pub fn stream_progress(&self) -> f64 {
        self.runner
            .borrow()
            .stream_progress()
            .map_or(-1.0, |progress| {
                f64::from(u32::try_from(progress.percent()).unwrap_or(100))
            })
    }

    /// Downloads the whole streamed archive into the browser's cache as fast
    /// as the link allows (turbo mode), so that the game can then be played
    /// offline; watch [`Self::stream_progress`]. No effect on a game that is
    /// not streamed.
    pub fn download_all(&self) {
        self.runner.borrow().download_all();
    }

    /// Whether every file of the streamed archive is stored: the game then
    /// needs no network. `false` for a game that is not streamed.
    pub fn stream_complete(&self) -> bool {
        self.runner
            .borrow()
            .stream_progress()
            .is_some_and(|progress| progress.state == StreamState::Complete)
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

    /// Ends the game so the page can start another on the same canvas: the
    /// frames stop, the key, pointer, gesture and focus listeners come off,
    /// the sound and speech go quiet and the audio context closes. The
    /// game's saves stay in `localStorage`. Does nothing the second time.
    pub fn stop(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        self.frames.cancel();
        self.listeners.remove_all();
        self.audio.shutdown();
        self.runner.borrow_mut().shut_down();
    }
}

impl Drop for WebRunner {
    /// A game never stopped keeps running without its handle, as it always
    /// has: the page owns its listeners.
    fn drop(&mut self) {
        if !self.stopped {
            self.listeners.leak();
        }
    }
}

/// A zero-width space the hidden `<input>` always holds while it has the
/// focus. A soft keyboard on Android drops Backspace (no event at all) on an
/// empty field; with the sentinel in it the deletion is seen as an `input`
/// event that leaves the field empty.
/// The title of a game whose `Game.dat` leaves it empty: `Game.exe` shows the editor's name.
const FALLBACK_TITLE: &str = wolf_host::assets::EMPTY_GAME_TITLE;

/// The title `Game.dat` of `files` gives, else [`FALLBACK_TITLE`] when it has a `Game.dat` with
/// an empty title; `None` when it holds no readable `Game.dat`.
fn game_title_of(files: &dyn GameFiles) -> Option<String> {
    wolf_host::game_title(files)
        .or_else(|| wolf_host::has_game_dat(files).then(|| FALLBACK_TITLE.to_owned()))
}

const IME_SENTINEL: &str = "\u{200B}";

/// The running game and what it is shown on.
struct Runner {
    host: EngineHost,
    keys: KeyMap,
    clock: TickClock,
    presenter: Presenter,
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
    /// The archive the game streams from, when it does.
    streaming: Option<StreamingSource>,
    /// When the map on screen is a new one to prefetch for.
    prefetch: PrefetchTrigger,
    /// The transfer the host holds for a map still downloading.
    transfer_guard: TransferGuard,
    /// Fetches in the background the rest of the archive the game streams
    /// from, when it does.
    saturator: Option<ArchiveSaturator>,
    /// Keeps the screen on while the game runs.
    wake_lock: WakeLock,
    /// Frames run; the overlay's download progress is read every few.
    frames: u32,
    /// The player's settings, and the modal that edits them.
    session: SettingsSession,
    /// Where the settings are kept, when the browser lets the page keep anything.
    storage: Option<LocalStorage>,
    /// The canvas the settings modal, the diagnostic HUD and the gear are shown on.
    overlay: OverlayCanvas,
    /// The pointers that went down on the gear or the modal: the settings own them until they lift.
    modal_pointers: HashSet<u64>,
    /// What the gamepads held at the last frame the settings modal was open: the baseline a new
    /// press is told from. `None` while the modal is closed.
    modal_pad: Option<InputSnapshot>,
    /// The pointers that went down on the open diagnostic panel, with the buffer y the last
    /// scrolled line and the last pan were measured from: the panel owns them until they lift.
    panel_pointers: HashMap<u64, (i32, i32)>,
    /// The overlay changed and has to be drawn again, ticks or not.
    overlay_dirty: bool,
    /// A Ctrl key is held: no-clip besides the developer setting.
    no_clip_held: bool,
    /// A developer fast-forward key (`F5`, backquote) is held.
    fast_forward_held: bool,
    /// The gamepad as the page was last dressed.
    pad_look: Option<PadLook>,
    /// The game's title, and the title the page shows now (the game may set its own in system
    /// string 60).
    title: String,
    title_shown: String,
}

impl Runner {
    /// Gets the map a held transfer waits for and lets it go on once the map
    /// and its images are here; a map that cannot be fetched drops the
    /// transfer, as a missing one always has.
    fn guard_transfer(&mut self) {
        let Some(source) = &self.streaming else {
            return;
        };
        let pending = self.host.pending_transfer().map(|p| p.target_map_id);
        match self.transfer_guard.next(pending) {
            GuardAction::Idle => {}
            GuardAction::Fetch { map_id, status } => source.hydrate_transfer(map_id, status),
            GuardAction::Resume => match self.host.resume_pending_transfer() {
                Ok(true) => {}
                Ok(false) => {
                    audio::warn("map transfer skipped: the map is not readable");
                    self.host.cancel_pending_transfer();
                }
                Err(error) => audio::warn(&format!("map transfer skipped: {error:?}")),
            },
            GuardAction::GiveUp => {
                audio::warn("map transfer skipped: the map could not be fetched");
                self.host.cancel_pending_transfer();
            }
        }
    }

    /// Puts the saturator of a streamed game in turbo mode.
    fn download_all(&self) {
        if let Some(saturator) = &self.saturator {
            saturator.set_turbo(true);
        }
    }

    /// How far the streamed archive is stored; `None` for a game that is not
    /// streamed.
    fn stream_progress(&self) -> Option<StreamProgress> {
        self.saturator.as_ref().map(ArchiveSaturator::progress)
    }

    /// Hands the overlay how far the streamed archive is stored, a few times
    /// a second.
    fn sync_stream_progress(&mut self) {
        const EVERY_FRAMES: u32 = 30;
        self.frames = self.frames.wrapping_add(1);
        if self.frames % EVERY_FRAMES != 1 {
            return;
        }
        self.host.set_stream_progress(self.stream_progress());
    }

    /// Fetches the files of the map on screen and of the maps it leads to
    /// ahead of need, the first frame on it: the game's boot map, and each
    /// map a transfer brings it to.
    fn prefetch_scene(&mut self) {
        let Some(source) = &self.streaming else {
            return;
        };
        if self.prefetch.entered(self.host.events.map_id) {
            source.prefetch(self.host.current_scene_dependencies());
        }
    }

    /// Runs the ticks due at `now` (a `requestAnimationFrame` timestamp)
    /// and presents the frame if any ran; MIDI music is rendered ahead
    /// every frame.
    fn frame(&mut self, now: f64) {
        self.transfer_guard.tick();
        self.guard_transfer();
        self.sync_stream_progress();
        self.prefetch_scene();
        if let Some(source) = &self.streaming {
            source.fetch_demanded();
        }
        // Safari's trailing `input` arrives within the `compositionend` task.
        self.just_composed = false;
        // A key or touch button may have closed the box since the last frame.
        self.sync_text_entry();
        let ticks = self.clock.advance(now);
        self.modal_gamepad();
        // The modal stands the game still; the time that passes is not caught up afterwards.
        if ticks == 0 || self.session.freezes_game() {
            self.audio.pump();
            // A switch still sliding on the open modal asks for frames as well.
            if std::mem::take(&mut self.overlay_dirty) || self.session.is_animating() {
                self.refresh_overlay();
            }
            return;
        }
        self.keys.set_gamepad(poll_gamepads(&self.navigator));
        // A finger resting on the canvas turns into a right click.
        self.keys.advance_pointer(self.clock.elapsed(ticks));
        self.keys.set_touch_conversion(self.host.touch_conversion());
        self.host.input = self.keys.snapshot();
        let began = now_ms();
        // The developer fast-forward runs several ticks for each one that is due.
        let simulated = ticks.saturating_mul(self.session.tick_multiplier(self.fast_forward_held));
        for _ in 0..simulated {
            self.host.step();
        }
        // A transfer a tick held for its map starts fetching it right away.
        self.guard_transfer();
        // One short buzz for the haptic ticks of the frame, where the browser can.
        if wants_buzz(self.host.take_haptics(), self.session.settings().haptics) {
            vibrate(&self.navigator, TAP_VIBRATION_MS);
        }
        self.host.record_ticks(
            Duration::from_secs_f64(now.max(0.0) / 1000.0),
            simulated,
            Duration::from_secs_f64((now_ms() - began).max(0.0) / 1000.0),
        );
        // A click made between frames has now been seen by a tick.
        self.keys.end_frame();
        self.update_title();
        self.sync_text_entry();
        self.audio.pump();
        let canvas = self.presenter.canvas();
        self.host.set_extend_aspect(extend_aspect(
            self.session.settings().extend_map,
            (canvas.client_width(), canvas.client_height()),
        ));
        let began = now_ms();
        self.host.render();
        self.host.record_draw(Duration::from_secs_f64(
            (now_ms() - began).max(0.0) / 1000.0,
        ));
        self.present_frame();
        self.overlay_dirty = false;
        self.refresh_overlay();
    }

    /// Shows the host's frame; a frame already uploaded is not uploaded again.
    fn present_frame(&mut self) {
        if let Err(error) = self
            .presenter
            .present_generation(self.host.shown_frame(), self.host.frame_generation())
        {
            web_sys::console::error_1(&error);
        }
    }

    /// Draws the overlay again: the settings modal when it is open, else the diagnostic HUD of
    /// the settings and the gear.
    fn refresh_overlay(&mut self) {
        let (width, height) = self.overlay.buffer_size();
        let detailed = self.session.settings().hud_mode == HudMode::Detailed;
        let stats = self.host.overlay_stats(detailed);
        let layer = self
            .session
            .compose_with_host(width, height, &stats, Some(&self.host));
        if let Err(error) = self.overlay.show(layer) {
            web_sys::console::error_1(&error);
        }
    }

    /// Puts the player's settings to work: what the host owns (volumes, tap switches, no-clip),
    /// then the gamepad's look on the page.
    fn apply_settings(&mut self) {
        self.session.sync_host(&mut self.host, self.no_clip_held);
        // The developer panel's Copy and Report chips.
        if let Some(clip) = self.session.take_hud_copy() {
            let note = diagnostics::copy_text(
                &self.document,
                &clip.text,
                clip.copy == wolf_host::slint_hud::HudCopy::Report,
            );
            self.session.set_hud_copy_status(clip.copy, note);
        }
        self.keys.set_long_press_ms(self.host.long_press_ms);
        let settings = self.session.settings();
        self.presenter
            .set_display(settings.scale_mode.into(), settings.filter_mode.into());
        self.dress_pad();
    }

    /// Sets the page's gamepad to the size, opacity, side and layout of the settings: custom
    /// properties and attributes of the root element, which the style sheet reads.
    fn dress_pad(&mut self) {
        let look = PadLook::from_settings(self.session.settings());
        if self.pad_look.as_ref() == Some(&look) {
            return;
        }
        if let Some(root) = self.document.document_element() {
            if let Some(html) = root.dyn_ref::<web_sys::HtmlElement>() {
                for (name, value) in look.properties() {
                    let _ = html.style().set_property(name, &value);
                }
            }
            let _ = root.set_attribute("data-pad-layout", look.layout_name());
            let _ = root.set_attribute("data-dpad-style", look.style_name());
            if look.left_handed {
                let _ = root.set_attribute("data-left-handed", "");
            } else {
                let _ = root.remove_attribute("data-left-handed");
            }
        }
        // A gamepad that goes away takes the fingers it held with it.
        let hid = self.pad_look.as_ref().is_some_and(|before| {
            before.shows_controls() != look.shows_controls()
                || before.shows_dpad() != look.shows_dpad()
        });
        if hid {
            self.keys.release_all();
        }
        self.pad_look = Some(look);
    }

    /// Writes the settings to the browser's storage when an edit is waiting. `held` is a pointer
    /// still on the modal, which defers the write so a slider drag saves once.
    fn save_settings(&mut self, held: bool) {
        if !self.session.take_save(held) {
            return;
        }
        if let Some(storage) = &self.storage
            && !save_settings(storage, self.session.settings())
        {
            audio::warn("the settings could not be saved: the browser's storage refused them");
        }
    }

    /// The modal opened or closed, or an edit was made: the game lets go of its keys when the
    /// modal opens (and the page's gamepad gives way to it), the settings reach the host, and the
    /// overlay is drawn again.
    fn settings_touched(&mut self, was_open: bool) {
        let open = self.session.is_open();
        if open != was_open {
            self.keys.release_all();
            if let Some(root) = self.document.document_element() {
                if open {
                    let _ = root.set_attribute("data-settings-open", "");
                } else {
                    let _ = root.remove_attribute("data-settings-open");
                }
            }
        }
        // "Export Logs": easywolf.log is downloaded and the modal says so.
        if self.session.take_log_export() {
            let status = diagnostics::export_logs(&self.document, Some(self.title.clone()));
            self.session.set_export_status(status);
        }
        // "Return to Launcher" has nowhere to go in a page that is the whole app: the press only
        // closes the modal.
        let _ = self.session.take_return_to_launcher();
        self.apply_settings();
        self.save_settings(open && !self.modal_pointers.is_empty());
        self.overlay_dirty = true;
    }

    /// While the settings modal is open the gamepads steer it: a new press of the D-pad or the
    /// stick moves, A confirms and B goes back. It runs every frame, ticks or not, as the game
    /// stands still behind the modal. The first frame it is open only takes the baseline, so a
    /// button held when it opened is no press.
    fn modal_gamepad(&mut self) {
        if !self.session.is_open() {
            self.modal_pad = None;
            return;
        }
        let now = poll_gamepads(&self.navigator);
        let before = self.modal_pad.replace(now);
        if let Some(nav) = before.and_then(|before| gamepad_settings_nav(&before, &now)) {
            self.session.nav(nav);
            self.settings_touched(true);
        }
    }

    /// A key for the settings modal: F2 opens and closes it, and while it is open it takes every
    /// press (the game and the developer HUD see none). True when the key was taken; a release
    /// never is, so no key stays held.
    fn settings_key(&mut self, code: &str, pressed: bool, repeat: bool) -> bool {
        if !pressed {
            return false;
        }
        let was_open = self.session.is_open();
        let toggle = is_settings_toggle(code);
        if !was_open && (!toggle || self.host.text_entry.is_some()) {
            return false;
        }
        if toggle {
            if !repeat {
                self.session.toggle();
                self.settings_touched(was_open);
            }
            return true;
        }
        if let Some(nav) = settings_nav(code) {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
        true
    }

    /// A pointer event for the open diagnostic panel: true when the panel owns this pointer (it
    /// went down while the panel was open), so the game never sees it. A press hits a tab, the
    /// close box, a page button or the backdrop; dragging scrolls the list.
    fn panel_pointer(&mut self, event: &PointerEvent) -> bool {
        let id = u64::try_from(event.pointer_id()).unwrap_or_default();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let (x, y) = self.overlay.to_buffer(client);
        let (width, height) = self.overlay.buffer_size();
        match event.type_().as_str() {
            "pointerdown"
                if event.button() == 0
                    && self.host.hud.is_open()
                    && !self.session.is_open()
                    && self.host.text_entry.is_none() =>
            {
                self.panel_pointers.insert(id, (x, y));
                let _ = self
                    .presenter
                    .canvas()
                    .set_pointer_capture(event.pointer_id());
                self.host.hud.handle_click(x, y, width, height);
                self.overlay_dirty = true;
                true
            }
            "pointermove" if self.panel_pointers.contains_key(&id) => {
                if let Some((anchor_x, anchor_y)) = self.panel_pointers.get(&id).copied() {
                    // The drag that went further moves the panel: down scrolls, sideways pans.
                    let (dx, dy) = (x - anchor_x, y - anchor_y);
                    if dx.abs() > dy.abs() {
                        if self.host.hud_pan(dx, self.session.hud_max_pan()) {
                            self.panel_pointers.insert(id, (x, anchor_y));
                            self.overlay_dirty = true;
                        }
                    } else if self.host.hud_drag(dy) {
                        self.panel_pointers.insert(id, (anchor_x, y));
                        self.overlay_dirty = true;
                    }
                }
                true
            }
            "pointerup" | "pointercancel" if self.panel_pointers.remove(&id).is_some() => true,
            _ => false,
        }
    }

    /// The mouse wheel over the canvas: scrolls the open diagnostic panel's list, and is the
    /// page's otherwise. True when the panel took it.
    fn wheel(&mut self, event: &WheelEvent) -> bool {
        if self.session.is_open() {
            // The open modal scrolls its page under the pointer. The DOM counts down as
            // positive, the modal a turn away from the player: the signs flip. A line is 48
            // pixels, a page ten lines of them.
            let scale = match event.delta_mode() {
                0 => 1.0,
                1 => 48.0,
                _ => 480.0,
            };
            #[allow(clippy::cast_possible_truncation)]
            let (dx, dy) = (
                -event.delta_x() as f32 * scale,
                -event.delta_y() as f32 * scale,
            );
            let client = (f64::from(event.client_x()), f64::from(event.client_y()));
            let (x, y) = self.overlay.to_buffer(client);
            let (width, height) = self.overlay.buffer_size();
            if self.session.scroll(x, y, dx, dy, width, height) {
                self.overlay_dirty = true;
            }
            // The page behind the modal does not scroll.
            return true;
        }
        if !self.host.hud.is_open() {
            // The game's own wheel (system variable 76): a notch is about 100 pixels or 3 lines
            // of a page, and the DOM counts down as positive. The page scrolls as it would.
            let notches = match event.delta_mode() {
                0 => event.delta_y() / 100.0,
                1 => event.delta_y() / 3.0,
                _ => event.delta_y(),
            };
            #[allow(clippy::cast_possible_truncation)]
            let notches = -notches.round() as i32;
            if notches != 0 {
                self.keys.add_wheel(notches);
            }
            return false;
        }
        // 0: pixels, 1: lines, 2: pages.
        let lines = match event.delta_mode() {
            0 => event.delta_y() / 20.0,
            1 => event.delta_y(),
            _ => event.delta_y() * 10.0,
        };
        #[allow(clippy::cast_possible_truncation)]
        let lines = lines.round() as i32;
        if lines != 0 {
            self.host.hud_scroll(lines);
            self.overlay_dirty = true;
        }
        true
    }

    /// Puts the title the game has set (system string 60) on the page, else the game's own.
    fn update_title(&mut self) {
        let wanted = self.host.title_bar().unwrap_or_else(|| self.title.clone());
        if wanted != self.title_shown {
            self.document.set_title(&wanted);
            self.title_shown = wanted;
        }
    }

    /// A pointer event for the settings: true when the settings own this pointer (it went down on
    /// the gear or the modal), so the game never sees it.
    fn settings_pointer(&mut self, event: &PointerEvent) -> bool {
        let id = u64::try_from(event.pointer_id()).unwrap_or_default();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let (x, y) = self.overlay.to_buffer(client);
        let (width, height) = self.overlay.buffer_size();
        match event.type_().as_str() {
            "pointerdown" => {
                // The primary button or a finger; the input box has the screen while it is open.
                if event.button() != 0 || self.host.text_entry.is_some() {
                    return false;
                }
                let was_open = self.session.is_open();
                if !self.session.press(x, y, width, height) {
                    return false;
                }
                // The pointer stays the settings' until it lifts, even when this press closed the
                // modal, so the game never sees half a touch.
                self.modal_pointers.insert(id);
                let _ = self
                    .presenter
                    .canvas()
                    .set_pointer_capture(event.pointer_id());
                self.settings_touched(was_open);
                true
            }
            "pointermove" if self.modal_pointers.contains(&id) => {
                // A drag over a slider sets it where the pointer is and edits nothing else.
                if self.session.drag(x, y, width, height) {
                    self.settings_touched(true);
                }
                true
            }
            "pointerup" | "pointercancel" if self.modal_pointers.remove(&id) => {
                // Lifting is what activates a button, a switch or a tab.
                if event.type_() == "pointerup" {
                    self.session.release(x, y, width, height);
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
        if self.panel_pointer(event) || self.settings_pointer(event) {
            return;
        }
        let rect = self.presenter.view_rect();
        // The game's screen, or the wider map "Extend Map" draws around it, which is what the
        // canvas shows.
        let scene = self.host.scene_size();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let at = mapped_point_extended(client, rect, scene, self.host.resolution());
        let kind = event.type_();
        self.keys.set_pointer_scale(rect, scene);
        if event.pointer_type() == "touch" {
            // A finger is the mouse by the engine's own rules: a tap is a
            // left click, a long press a right click.
            let id = u64::try_from(event.pointer_id()).unwrap_or_default();
            match kind.as_str() {
                "pointerdown" => {
                    self.keys.touch_start(id, at);
                    // Touching a choice row highlights it at once.
                    self.keys.assist_drag(&mut self.host);
                }
                "pointermove" => {
                    self.keys.touch_move(id, at);
                    // A drag on a script screen waiting for the keys moves the selection
                    // with the finger, or presses directions; elsewhere it is dropped.
                    self.keys.assist_drag(&mut self.host);
                }
                "pointercancel" => {
                    self.keys.touch_cancel(id);
                    self.keys.assist_drag(&mut self.host);
                }
                "pointerup" => {
                    self.keys.touch_end(id);
                    // The drag is over: the selection stays where the finger left it.
                    self.keys.assist_drag(&mut self.host);
                    // A tap while a message is shown or on a choice row, or two
                    // fingers, for a game whose windows ignore the mouse.
                    if let Some(tap) = self.keys.take_tap() {
                        self.host.assist_tap(tap);
                    }
                }
                _ => {}
            }
            return;
        }
        // The mouse and the pen drive the same pointer: a click is a tap, a drag with the
        // left button drags, and moving with no button down hovers. The game still reads
        // the mouse itself, as the buttons it holds.
        match kind.as_str() {
            "pointerdown" => {
                if let Some(bit) = button_bit(event.button()) {
                    // The drag goes on outside the canvas, and the release comes back to it.
                    let _ = self
                        .presenter
                        .canvas()
                        .set_pointer_capture(event.pointer_id());
                    self.keys.mouse_button(bit, true, at);
                    self.keys.assist_drag(&mut self.host);
                }
            }
            "pointermove" => {
                self.keys.mouse_sync_buttons(event.buttons(), at);
                self.keys.mouse_move(at);
                self.keys.assist_drag(&mut self.host);
            }
            "pointerup" => {
                if let Some(bit) = button_bit(event.button()) {
                    self.keys.mouse_button(bit, false, at);
                    self.keys.assist_drag(&mut self.host);
                    if let Some(tap) = self.keys.take_tap() {
                        self.host.assist_tap(tap);
                    }
                }
            }
            "pointercancel" => {
                self.keys.mouse_cancel();
                self.keys.assist_drag(&mut self.host);
            }
            // The mouse left the canvas: it hovers nothing now.
            "pointerleave" => {
                self.keys.mouse_move(None);
                self.keys.assist_drag(&mut self.host);
            }
            _ => {}
        }
    }

    /// The input box takes the presses while it is open; releases still
    /// reach the key map so no key stays held. A press the IME is working on
    /// is left to it: its text arrives with `compositionend`.
    fn key(&mut self, event: &KeyboardEvent, pressed: bool) {
        if pressed {
            self.audio.resume();
        }
        if self.settings_key(&event.code(), pressed, event.repeat()) {
            event.prevent_default();
            return;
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
            let code = event.code();
            self.hud_input(&code, pressed, event.repeat()) || self.keys.handle(&code, pressed)
        };
        // The hidden `<input>` has the focus while typing; the key must not
        // reach it as well, or `input` would type it a second time.
        if bound && (typing || self.owns_keys()) {
            event.prevent_default();
        }
    }

    /// Applies the developer keys: Ctrl held is no-clip (the game sees the
    /// key too, so this is never true for it), and the HUD's keys open,
    /// close and page the overlay. True when the HUD took the key, so the
    /// game must not see it.
    fn hud_input(&mut self, code: &str, pressed: bool, repeat: bool) -> bool {
        if is_no_clip_key(code) {
            self.no_clip_held = pressed;
            self.session.sync_host(&mut self.host, pressed);
            return false;
        }
        if is_fast_forward_key(code) {
            self.fast_forward_held = pressed;
            return false;
        }
        let Some(key) = hud_key(code) else {
            return false;
        };
        if !pressed {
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
        let taken = self.host.hud_key(key);
        if taken {
            self.overlay_dirty = true;
        }
        taken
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

    /// Leaves the page as the game found it: no key held, no input box.
    fn shut_down(&mut self) {
        self.save_settings(false);
        self.keys.release_all();
        self.composing = false;
        self.entry_open = false;
        if let Some(root) = self.document.document_element() {
            let _ = root.remove_attribute("data-text-entry");
        }
        let _ = self.ime_input.blur();
        speech::cancel();
        if let Some(saturator) = self.saturator.take() {
            saturator.stop();
        }
        self.wake_lock.release();
    }

    /// Releases are not delivered while the page is unfocused; never leave
    /// keys stuck.
    fn focus(&mut self, focused: bool) {
        if !focused {
            self.no_clip_held = false;
            self.fast_forward_held = false;
            self.session.sync_host(&mut self.host, false);
            self.modal_pointers.clear();
            self.panel_pointers.clear();
            self.save_settings(false);
            self.keys.release_all();
        }
        self.host.set_window_active(focused);
        if focused {
            // A browser lets the lock go when the page is hidden.
            self.wake_lock.request();
        }
    }
}

/// The play time's clock (system variables 28 to 31): the page's `performance.now()`.
struct WebClock;

impl wolf_core::play_time::MonotonicClock for WebClock {
    fn now_ms(&self) -> u64 {
        // `performance.now()` is never negative; the fraction of a millisecond is dropped.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let ms = now_ms().max(0.0) as u64;
        ms
    }
}

/// Milliseconds on the page's monotonic clock, 0 without one.
fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |performance| performance.now())
}

/// The game keys held on the connected gamepads with the standard mapping, or with none: many
/// generic USB and Bluetooth controllers report an empty mapping and still number their
/// buttons and axes as the standard does. Other mappings and `getGamepads()` errors (a page
/// the permissions policy denies gamepads) hold none.
fn poll_gamepads(navigator: &Navigator) -> InputSnapshot {
    let Ok(pads) = navigator.get_gamepads() else {
        return InputSnapshot::default();
    };
    pads.iter()
        .filter_map(|pad| pad.dyn_into::<Gamepad>().ok())
        .filter(|pad| {
            pad.connected()
                && matches!(
                    pad.mapping(),
                    GamepadMappingType::Standard | GamepadMappingType::None
                )
        })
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

/// Attaches the keyboard, gesture and focus listeners to `window`, and the
/// pointer ones to the canvas, recording them in `listeners`.
fn listen(
    window: &Window,
    runner: &Rc<RefCell<Runner>>,
    listeners: &mut Listeners,
) -> Result<(), JsValue> {
    for (name, pressed) in [("keydown", true), ("keyup", false)] {
        let runner = runner.clone();
        listeners.add(window, name, move |event: KeyboardEvent| {
            runner.borrow_mut().key(&event, pressed);
        })?;
    }
    // Browsers let audio start on these gestures only (`keydown` above too); a
    // dropped game (`drop`) is one the player started on purpose.
    for name in ["pointerdown", "pointerup", "touchend", "click", "drop"] {
        let audio = runner.borrow().audio.clone();
        listeners.add(window, name, move |_: Event| audio.resume())?;
    }
    // The pointer is the canvas's; a right click is the game's, not the
    // page's menu.
    let canvas: EventTarget = runner.borrow().presenter.canvas().clone().into();
    for name in [
        "pointerdown",
        "pointermove",
        "pointerup",
        "pointercancel",
        "pointerleave",
    ] {
        let runner = runner.clone();
        listeners.add(&canvas, name, move |event: PointerEvent| {
            runner.borrow_mut().pointer(&event);
        })?;
    }
    {
        let runner = runner.clone();
        listeners.add(&canvas, "wheel", move |event: WheelEvent| {
            if runner.borrow_mut().wheel(&event) {
                event.prevent_default();
            }
        })?;
    }
    listeners.add(&canvas, "contextmenu", |event: Event| {
        event.prevent_default()
    })?;
    listen_ime(&runner.borrow().ime_input, runner, listeners)?;
    for (name, focused) in [("focus", true), ("blur", false)] {
        let runner = runner.clone();
        listeners.add(window, name, move |_: Event| {
            runner.borrow_mut().focus(focused);
        })?;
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
fn listen_ime(
    input: &HtmlInputElement,
    runner: &Rc<RefCell<Runner>>,
    listeners: &mut Listeners,
) -> Result<(), JsValue> {
    let target: EventTarget = input.clone().into();
    let state = runner.clone();
    listeners.add(&target, "compositionstart", move |_: CompositionEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = true;
        }
    })?;

    let state = runner.clone();
    listeners.add(&target, "compositionend", move |event: CompositionEvent| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = false;
            if let Some(edit) = composition_end_edit(event.data().as_deref()) {
                runner.host.text_entry_key(edit);
            }
            runner.just_composed = true;
            runner.ime_input.set_value(IME_SENTINEL);
        }
    })?;

    let state = runner.clone();
    listeners.add(&target, "input", move |event: InputEvent| {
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
    })?;

    let state = runner.clone();
    listeners.add(&target, "blur", move |_: Event| {
        if let Ok(mut runner) = state.try_borrow_mut() {
            runner.composing = false;
            runner.ime_input.set_value(IME_SENTINEL);
        }
    })
}

type FrameCallback = Closure<dyn FnMut(f64)>;

/// The animation-frame loop of a game.
struct FrameLoop {
    window: Window,
    /// The callback, which requests the next frame with itself.
    callback: Rc<RefCell<Option<FrameCallback>>>,
    /// The frame requested last.
    pending: Rc<Cell<i32>>,
}

impl FrameLoop {
    /// Withdraws the requested frame and frees the callback.
    fn cancel(&self) {
        self.window.cancel_animation_frame(self.pending.get()).ok();
        self.callback.borrow_mut().take();
    }
}

/// Runs [`Runner::frame`] on every animation frame, from the next one on.
fn run_frames(window: &Window, runner: Rc<RefCell<Runner>>) -> Result<FrameLoop, JsValue> {
    let callback: Rc<RefCell<Option<FrameCallback>>> = Rc::new(RefCell::new(None));
    let pending = Rc::new(Cell::new(0));
    let next = callback.clone();
    let requested = pending.clone();
    let frame_window = window.clone();
    *callback.borrow_mut() = Some(Closure::new(move |now: f64| {
        runner.borrow_mut().frame(now);
        // Command 175 ended the game: no further frames. The page hears of it as a `wolf-exit`
        // event on the window and goes back to its drop zone.
        if runner.borrow().host.should_exit {
            if let Ok(event) = web_sys::Event::new("wolf-exit") {
                let _ = frame_window.dispatch_event(&event);
            }
            return;
        }
        if let Some(next) = next.borrow().as_ref() {
            match frame_window.request_animation_frame(next.as_ref().unchecked_ref()) {
                Ok(handle) => requested.set(handle),
                Err(error) => web_sys::console::error_1(&error),
            }
        }
    }));
    let first = callback.borrow();
    let first = first.as_ref().ok_or("no frame callback")?;
    pending.set(window.request_animation_frame(first.as_ref().unchecked_ref())?);
    Ok(FrameLoop {
        window: window.clone(),
        callback: callback.clone(),
        pending,
    })
}

fn log(message: &str) {
    web_sys::console::log_1(&JsValue::from_str(message));
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_game_dat_without_a_title_is_titled_after_the_editor() {
        use wolf_host::MemoryFiles;
        let mut files = MemoryFiles::new();
        files.insert(
            "BasicData/Game.dat",
            wolf_parsers::game_dat::game_dat_with_titles("", ""),
        );
        assert_eq!(game_title_of(&files).as_deref(), Some("WOLF RPG Editor"));

        let mut files = MemoryFiles::new();
        files.insert(
            "BasicData/Game.dat",
            wolf_parsers::game_dat::game_dat_with_titles("", "ランブルパレード"),
        );
        assert_eq!(game_title_of(&files).as_deref(), Some("ランブルパレード"));
        assert_eq!(game_title_of(&MemoryFiles::new()), None);
    }

    #[test]
    fn no_files_leave_the_game_synthetic() {
        assert!(WebGame::new().game_files().is_none());
    }

    #[test]
    fn archive_keys_add_to_the_platform_set_and_a_second_call_replaces_the_first() {
        let registry = ContainerRegistry::builtin();
        assert!(!registry.has_custom_archive_keys());

        apply_archive_keys(&registry, "v8_350_salts = [\"000102\"]\n").unwrap();
        assert!(registry.has_custom_archive_keys());

        // A second call replaces the first: the empty text that follows clears both.
        apply_archive_keys(&registry, "v8_350_salts = [\"AABBCC\"]\n").unwrap();
        assert!(registry.has_custom_archive_keys());

        // An empty text is a clear.
        apply_archive_keys(&registry, "").unwrap();
        assert!(!registry.has_custom_archive_keys());
        apply_archive_keys(&registry, "# only a comment\n").unwrap();
        assert!(!registry.has_custom_archive_keys());
    }

    #[test]
    fn an_invalid_archive_keys_text_is_an_error_that_names_the_line_not_the_bytes() {
        let registry = ContainerRegistry::builtin();
        apply_archive_keys(&registry, "v8_350_salts = [\"000102\"]\n").unwrap();
        let text = "# first\nv8_350_salts = [\"ABCDEF12\"]\n";
        let error = apply_archive_keys(&registry, text).unwrap_err();
        assert!(error.contains("line 2"), "{error}");
        assert!(!error.to_ascii_uppercase().contains("ABCDEF12"), "{error}");
        let error = apply_archive_keys(&registry, "v8_350_salts = [\"zz11\"]\n").unwrap_err();
        assert!(!error.contains("zz11"), "{error}");
        // A bad text leaves what was applied before in place.
        assert!(registry.has_custom_archive_keys());
    }

    #[test]
    fn a_dropped_game_with_a_locked_container_plays_once_the_passphrase_is_given() {
        use wolf_host::stub_container::{locked_container, registry};
        let archive = locked_container(&[("BGM/Song.ogg", b"OggS")], b"synthetic");
        let mut game = WebGame::with_registry(registry());
        game.take_entries(
            vec![
                "Game/Data/BasicData/Game.dat".into(),
                "Game/Data/SE.stub".into(),
            ],
            vec![vec![0], archive],
        )
        .unwrap();
        assert_eq!(game.needs_key(), true);
        assert!(game.refusal().is_some());

        // "synthetic" in hexadecimal.
        game.set_game_passphrase("73 79 6e 74 68 65 74 69 63")
            .unwrap();
        assert_eq!(game.refusal(), None);
        assert_eq!(game.needs_key(), false);
        let files = game.game_files().expect("files");
        assert_eq!(files.read("SE/BGM/Song.ogg"), Some(b"OggS".to_vec()));
    }

    #[test]
    fn a_dropped_folder_of_a_renamed_protected_archive_is_refused() {
        let paths = vec!["G/GamePro.exe".to_owned(), "G/Data.assets".to_owned()];
        assert_eq!(
            WebGame::drop_refusal(paths).as_deref(),
            Some("This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support.")
        );
        assert_eq!(WebGame::drop_refusal(vec!["G/Game.exe".to_owned()]), None);
    }

    #[test]
    fn loose_files_are_served_as_added() {
        let mut game = WebGame::new();
        game.add_file(r"BasicData\Game.dat", vec![1, 2]);
        let files = game.game_files().expect("files");
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1, 2]));
    }

    #[test]
    fn a_dropped_container_is_mounted_below_the_loose_files() {
        use wolf_host::stub_container::{container, registry};
        let sound = "SE/Outside.ogg";
        let mut game = WebGame::with_registry(registry());
        game.add_file("BasicData/Game.dat", vec![1]);
        game.add_file("SE.stub", container(&[("Outside.ogg", b"OggS")]));
        let files = game.game_files().expect("files");
        assert!(
            files
                .read(sound)
                .expect("from SE.stub")
                .starts_with(b"OggS")
        );
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1]));
        assert_eq!(files.read("SE/NoSuchSound.ogg"), None);
    }

    /// A UTF-8 `Game.dat` whose title is `title` (raw bytes, null-terminated).
    fn game_dat_titled(title: &[u8]) -> Vec<u8> {
        fn wolf_str(bytes: &[u8]) -> Vec<u8> {
            let mut out = u32::try_from(bytes.len()).unwrap().to_le_bytes().to_vec();
            out.extend_from_slice(bytes);
            out
        }
        let mut b = vec![0x00];
        b.extend_from_slice(&[0x57, 0x00, 0x00, 0x4F, 0x4C, 0x00, 0x46, 0x4D]);
        b.push(0x55);
        b.extend(5u32.to_le_bytes());
        b.extend([12, 0, 0, 0, 30]);
        b.extend(4u32.to_le_bytes());
        b.extend(wolf_str(title));
        b.extend(wolf_str(b"\0"));
        b.extend(wolf_str(&[0xFF, 0x80, 0x00]));
        b.extend(wolf_str(b"Font\0"));
        b.extend(1234u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(18u32.to_le_bytes());
        for i in 0..16u16 {
            b.extend(i.to_le_bytes());
        }
        b.extend(640u16.to_le_bytes());
        b.extend(480u16.to_le_bytes());
        b.extend(11u32.to_le_bytes());
        b.extend(22u32.to_le_bytes());
        b.extend([0xAA, 0xBB, 0xCC]);
        b.push(0xC4);
        b
    }

    #[test]
    fn a_game_with_an_empty_title_is_a_game_named_after_the_editor() {
        let mut game = WebGame::new();
        game.take_entries(
            vec!["Game/Data/BasicData/Game.dat".into()],
            vec![game_dat_titled(b"\0")],
        )
        .unwrap();
        assert_eq!(game.title().as_deref(), Some("WOLF RPG Editor"));
        assert_eq!(game.has_game(), true);
    }

    #[test]
    fn a_game_keeps_its_own_title() {
        let mut game = WebGame::new();
        game.take_entries(
            vec!["Game/Data/BasicData/Game.dat".into()],
            vec![game_dat_titled(b"Mine\0")],
        )
        .unwrap();
        assert_eq!(game.title().as_deref(), Some("Mine"));
        assert_eq!(game.has_game(), true);
    }

    #[test]
    fn a_drop_without_a_game_has_no_title_and_no_game() {
        let mut game = WebGame::new();
        game.take_entries(vec!["Game/Data/BasicData/Game.dat".into()], vec![vec![0]])
            .unwrap();
        assert_eq!(game.title(), None);
        assert_eq!(game.has_game(), false);
    }
}
