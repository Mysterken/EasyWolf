//! The game handle the page drives (`WebGame`): the dropped or streamed files, the
//! archive keys, and the start that hands over to a `WebRunner`.

use super::*;
use wolf_host::containers::read_whole;

/// Makes `registry` try the platform's archive parameters plus those of the `keys.toml` text
/// `cfg`, replacing what an earlier call gave (an empty `cfg` leaves the platform's alone).
///
/// # Errors
///
/// `cfg` is not in the format: the message names a line and a field, never the bytes written.
pub(super) fn apply_archive_keys(registry: &ContainerRegistry, cfg: &str) -> Result<(), String> {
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
    pub(super) files: MemoryFiles,
    /// The game of [`Self::load_zip`] or [`Self::load_entries`], its `.wolf`
    /// archives mounted; it replaces `files`.
    pub(super) dropped: Option<Arc<dyn GameFiles>>,
    /// The files in `dropped`.
    pub(super) dropped_count: usize,
    /// The files of a dropped game, kept to open its archives again when the
    /// player gives the game passphrase of one ([`Self::set_game_passphrase`]).
    pub(super) dropped_base: Option<Arc<MemoryFiles>>,
    /// Fonts beside the dropped game's `Data` folder.
    pub(super) fonts: Vec<Vec<u8>>,
    pub(super) icon: Option<Vec<u8>>,
    pub(super) title: Option<String>,
    pub(super) whole_tile_step: bool,
    /// The archive the game is streamed from ([`stream_game`]); its
    /// scenes are fetched ahead as the game runs.
    pub(super) streaming: Option<StreamingSource>,
    /// [`Self::download_all`] was asked for before the game started.
    pub(super) download_all: bool,
    /// The container formats the game's files are read from.
    pub(super) registry: Rc<ContainerRegistry>,
    /// The creator's pack manifest (`easywolf.toml`) found at the game's root or in its data
    /// folder ([`pack::manifest_index`]); `None` plays the game unpackaged.
    pub(super) pack_config: Option<Vec<u8>>,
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
/// It reads the container formats of this build ([`wolf_plugin::container_registry`]).
///
/// # Errors
///
/// The size is not one, a request fails, or the archive cannot be read.
#[wasm_bindgen]
pub async fn stream_game(url: String, total_archive_size: f64) -> Result<WebGame, JsValue> {
    stream_game_with(
        url,
        total_archive_size,
        Rc::new(wolf_plugin::container_registry()),
    )
    .await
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
    let (entries, directory_start) =
        streaming::fetch_archive_entries(&remote.url, size, remote.cache.as_ref()).await?;
    // The creator's manifest lies beside `Data/`, outside the index made below.
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    let manifest = pack::manifest_index(&names).and_then(|at| entries.get(at));
    let pack_config = match manifest {
        Some(entry) => streaming::fetch_loose_entry(&remote, entry, PACK_CONFIG_KEY).await,
        None => None,
    };
    let index = Rc::new(
        wolf_host::streaming::StreamingIndex::new_reading(
            entries,
            size,
            wolf_host::ArchiveNames::of(&registry),
        )
        .with_directory_start(directory_start),
    );
    // So that the next visit can open the cache of this size without asking
    // the server for it.
    streaming::store_archive_size(&remote.url, size);
    let vfs = Arc::new(StreamingVfs::new(Some((*index).clone())));
    streaming::hydrate_tier1_boot(&remote, &index, &vfs, &registry).await?;
    let fonts = streaming::boot_font_paths(&index)
        .iter()
        .filter_map(|path| vfs.read(path))
        .collect();
    // A game packaged in `.wolf` archives has them fetched whole above; they
    // are read in memory, below the loose entries still to come.
    let files: Arc<dyn GameFiles> = wolf_host::mount_archives_with(vfs.clone(), &registry);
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
        pack_config,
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

/// The boot line of the console: the game's title, resolution, frame rate, map and what is
/// synthetic.
fn log_boot(loaded: &wolf_host::LoadedGame) {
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
}

/// The browser's language, which names the pad buttons; Japanese when it gives none.
fn browser_language() -> wolf_core::SystemLanguage {
    let locale = web_sys::window().and_then(|window| window.navigator().language());
    wolf_core::SystemLanguage::from_locale_name(&locale.unwrap_or_default())
}

/// The game's folder for event files and saves, kept per game under its `title` in the
/// page's localStorage (in memory until the page closes when there is none).
fn web_folder(files: Option<Arc<dyn GameFiles>>, title: &str) -> WebFolder {
    let folder = WebFolder::new(files, title);
    match LocalStorage::open() {
        Some(storage) => folder.with_store(Box::new(storage)),
        None => {
            audio::warn("no localStorage; saves last until the page closes");
            folder
        }
    }
}

/// The game's sound. A dropped game starts it at once: the page's drop handler is the last
/// gesture, and the context made after it would otherwise wait for the next click.
fn web_audio_of(files: Option<Arc<dyn GameFiles>>, dropped: bool) -> WebAudio {
    let audio = WebAudio::new(files);
    if dropped {
        audio.resume();
    }
    audio
}

/// Gives "Save anywhere" the moments of the game titled `title`, where the browser keeps them.
fn keep_moments(session: &mut SettingsSession, title: &str) {
    // Fingers get the large buttons.
    session.set_touch_screen(
        web_sys::window().is_some_and(|window| window.navigator().max_touch_points() > 0),
    );
    let moments = crate::moments::WebMoments::open(title);
    session.set_moment_files(moments.map(|moments| Box::new(moments) as _));
}

/// The page as the game finds it: focused or not, shown or hidden, under the pack's `[runtime]`
/// table of `policy`.
fn page_of(document: &Document, policy: &SettingsPolicy) -> PageRuntime {
    PageRuntime::new(
        policy.runtime_behavior(),
        document.has_focus().unwrap_or(true),
        document.visibility_state() == web_sys::VisibilityState::Visible,
    )
}

/// The game's policy on the browser ([`pack::policy_of`]); a manifest's preset is logged.
fn game_policy(manifest: Option<&[u8]>) -> SettingsPolicy {
    let policy = pack::policy_of(manifest);
    if manifest.is_some() {
        log(&format!(
            "EasyWolf: pack manifest, preset {}",
            policy.preset().name()
        ));
    }
    policy
}

/// The cache key the streamed archive's manifest is kept under, apart from the `Data` folder's
/// files (no path of the folder starts with `/`).
const PACK_CONFIG_KEY: &str = "/easywolf.toml";

/// The player's settings session under the game's `policy` ([`pack::policy_of`]), read from
/// `storage` between the manifest's defaults and its locks: the key hints on (a keyboard may be
/// behind the page), the page's color scheme for the "System" theme, and the desktop layout
/// for a page whose main pointer is a mouse (a desktop's screen is not a phone's however
/// many pixels it has; a touch screen keeps the guess from the window).
fn web_settings(
    window: &web_sys::Window,
    storage: Option<&LocalStorage>,
    policy: SettingsPolicy,
) -> SettingsSession {
    let settings = load_settings_with(storage.map(|storage| storage as &dyn SaveStore), &policy);
    let mut session = SettingsSession::with_policy(settings, policy);
    session.set_show_key_hints(true);
    session.set_font(wolf_host::FontLibrary::system_ui_font());
    session.set_system_light(
        web_sys::window()
            .and_then(|window| window.match_media("(prefers-color-scheme: light)").ok())
            .flatten()
            .map(|query| query.matches()),
    );
    let touch_first = window
        .match_media("(pointer: coarse)")
        .ok()
        .flatten()
        .is_some_and(|query| query.matches());
    if !touch_first {
        wolf_host_ui::slint_overlay::set_ui_preset(wolf_host_ui::slint_overlay::UiPreset::Desktop);
    }
    session
}

/// The browser's host settings: text input in the page, the tap assist (only a finger makes
/// a tap, so a mouse never reaches it), touch navigation of script screens, probe taps (a
/// tap selects the item under the finger and a second tap confirms; a drag moves the
/// selection with the finger; on in the browser until the player's "Menu Tap Probing" setting,
/// on by default, is laid over it), then the player's choices over them, the high-resolution interface, a new random seed (`Date.now()` is
/// whole milliseconds) and the whole-tile override.
fn configure_web_host(host: &mut EngineHost, session: &mut SettingsSession, whole_tile_step: bool) {
    host.interactive_text_input = true;
    host.tap_assist = true;
    host.touch_navigation = true;
    host.probe_taps = true;
    session.sync_host(host, false);
    host.use_high_res_ui();
    #[allow(clippy::cast_possible_truncation)]
    let seed = js_sys::Date::now() as u64;
    host.events.world.set_random(SeededRandom::new(seed));
    if whole_tile_step {
        host.events.step_unit = StepUnit::Whole;
    }
    // A still scene keeps its frame's generation, and the presenter the texture it has.
    let query = web_sys::window()
        .and_then(|window| window.location().search().ok())
        .unwrap_or_default();
    host.set_repeated_frames_detected(!crate::presenter::presents_every_frame(&query));
}

#[wasm_bindgen]
impl WebGame {
    #[wasm_bindgen(constructor)]
    /// Creates the handle with default settings, reading the container formats of this build
    /// ([`wolf_plugin::container_registry`]).
    pub fn new() -> Self {
        Self::with_registry(wolf_plugin::container_registry())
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
    ///
    /// The archive stays on the JavaScript heap ([`JsBytesSource`]): it is read by ranges, and
    /// each file of the game is unpacked in turn and put back there.
    pub fn load_zip(&mut self, zip_bytes: js_sys::Uint8Array) -> Result<u32, JsValue> {
        self.take_archive(Arc::new(JsBytesSource::from_js(zip_bytes)))
            .map_err(|error| JsValue::from_str(&error.to_string()))
    }

    /// Takes the game from the files of a dropped folder: `paths[i]` (`/` or
    /// `\` separated, from the folder dropped or above it) names the file
    /// `payloads[i]` holds. The payloads are `Uint8Array`s, which stay on the
    /// JavaScript heap ([`JsBytesSource`]). The `Data` folder is found as in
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
        let sources = payloads
            .into_iter()
            .map(|payload| Arc::new(JsBytesSource::from_js(payload)) as Arc<dyn ByteSource>)
            .collect();
        self.take_sources(paths, sources)
            .map_err(|error| JsValue::from_str(&error.to_string()))
    }

    /// Which of the files of a dropped folder to read: the indices into
    /// `paths` of those a game uses ([`sideload::needed_entries`]), so that
    /// the rest of a large folder is never read. Empty when the folder holds
    /// no WOLF game.
    pub fn needed_entries(paths: Vec<String>) -> Vec<u32> {
        let registry = wolf_plugin::container_registry();
        let needed = sideload::needed_entries_reading(&paths, ArchiveNames::of(&registry))
            .into_iter()
            .filter_map(|index| u32::try_from(index).ok())
            .collect();
        // The creator's `easywolf.toml` beside `Data/` is read too.
        pack::with_manifest(&paths, needed)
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
    pub(super) fn reopen_archives(&mut self) {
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
    /// ([`sideload::refusal_for_paths_reading`] with the archives this build reads,
    /// [`wolf_plugin::container_registry`]); `None` when they can be tried.
    pub fn drop_refusal(paths: Vec<String>) -> Option<String> {
        let registry = wolf_plugin::container_registry();
        sideload::refusal_for_paths_reading(&paths, ArchiveNames::of(&registry))
            .map(|refusal| refusal.to_string())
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
        install_panic_hook_once();
        let window = web_sys::window().ok_or("no window")?;
        let document = window.document().ok_or("no document")?;
        let canvas: HtmlCanvasElement = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| format!("no element #{canvas_id}"))?
            .dyn_into()?;

        // A game dropped on the page comes with the gesture of the drop.
        let dropped = self.dropped.is_some();
        let files = self.game_files();
        // The manifest found beside `Data/`, else one the data folder itself holds (the files a
        // page added one by one).
        let manifest = (self.pack_config.take()).or_else(|| {
            files
                .as_deref()
                .and_then(|files| files.read(PACK_CONFIG_FILE))
        });
        let streaming = self.streaming.take();
        let fonts = std::mem::take(&mut self.fonts);
        let loaded = AssetLoader::load_from(files.clone());
        if let Some(refusal) = loaded.refusal {
            return Err(JsValue::from_str(&refusal.to_string()));
        }
        log_boot(&loaded);
        document.set_title(&loaded.title);
        wolf_host::crash_report::set_game(Some(loaded.title.clone()));
        let fps = loaded.fps;
        // Saves are kept per game, under its title.
        let loaded_title = loaded.title.clone();
        let mut host = EngineHost::new(loaded);
        host.set_clock(Rc::new(WebClock));
        host.set_system_language(browser_language());
        host.set_warning_sink(Box::new(audio::warn));
        host.add_game_fonts(fonts);
        host.set_game_folder(Rc::new(web_folder(files.clone(), &loaded_title)));
        let web_audio = web_audio_of(files, dropped);
        // The player's settings: the volumes sit in front of the audio, the rest follow below.
        let storage = LocalStorage::open();
        let policy = game_policy(manifest.as_deref());
        let page = page_of(&document, &policy);
        let mut session = web_settings(&window, storage.as_ref(), policy);
        host.set_audio(session.wrap_audio(Box::new(web_audio.clone())));
        keep_moments(&mut session, &loaded_title);
        configure_web_host(&mut host, &mut session, self.whole_tile_step);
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
            overlay_size: (0, 0),
            modal_pointers: HashSet::new(),
            quick_pointers: HashSet::new(),
            modal_pad: None,
            pad_gate: wolf_host::gamepad::PadGate::default(),
            taken_keys: HashSet::new(),
            panel_pointers: HashMap::new(),
            overlay_dirty: true,
            no_clip_chord: NoClipChord::default(),
            fast_forward_held: false,
            pad_look: None,
            page,
            title: loaded_title.clone(),
            title_shown: loaded_title.clone(),
        }));
        runner.borrow_mut().apply_settings();
        // A game that starts in a background tab starts silent, if the pack mutes one.
        runner.borrow_mut().sync_presence();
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
    pub(super) runner: Rc<RefCell<Runner>>,
    pub(super) audio: WebAudio,
    pub(super) listeners: Listeners,
    pub(super) frames: FrameLoop,
    pub(super) stopped: bool,
}

impl WebGame {
    /// A game that reads the container formats of `registry`; [`Self::new`]
    /// reads this build's ([`wolf_plugin::container_registry`]).
    pub fn with_registry(registry: ContainerRegistry) -> Self {
        Self {
            registry: Rc::new(registry),
            ..Self::default()
        }
    }

    /// The dropped game, else the files the page added, with each `.wolf`
    /// archive among them mounted ([`wolf_host::open_memory_files`]); `None`
    /// without files.
    pub(super) fn game_files(&mut self) -> Option<Arc<dyn GameFiles>> {
        if let Some(dropped) = self.dropped.take() {
            return Some(dropped);
        }
        let files = std::mem::take(&mut self.files);
        (!files.is_empty()).then(|| wolf_host::open_memory_files_with(files, &self.registry))
    }

    /// Takes the game of the `.zip`, `.7z` or `.rar` archive `source`.
    fn take_archive(&mut self, source: Arc<dyn ByteSource>) -> Result<u32, SideloadError> {
        let loaded = sideload::load_archive_source_reading(
            source.clone(),
            ArchiveNames::of(&self.registry),
            |bytes| Arc::new(JsBytesSource::from_vec(bytes)),
        )?;
        let count = self.take_dropped(loaded);
        self.pack_config = pack::zip_manifest(source);
        Ok(count)
    }

    /// Takes the game of the files `sources`, named by `paths`.
    fn take_sources(
        &mut self,
        paths: Vec<String>,
        sources: Vec<Arc<dyn ByteSource>>,
    ) -> Result<u32, SideloadError> {
        if paths.len() != sources.len() {
            return Err(SideloadError::new(format!(
                "{} paths for {} files",
                paths.len(),
                sources.len()
            )));
        }
        let pack_config = pack::manifest_index(&paths)
            .and_then(|at| sources.get(at))
            .and_then(|source| read_whole(&**source).ok());
        let loaded = sideload::ingest_sources_reading(
            paths.into_iter().zip(sources),
            Ok,
            ArchiveNames::of(&self.registry),
        )?;
        let count = self.take_dropped(loaded);
        self.pack_config = pack_config;
        Ok(count)
    }

    /// [`Self::load_zip`] of `zip_bytes`, for the tests, which have no JavaScript array.
    #[cfg(test)]
    pub(super) fn take_zip(&mut self, zip_bytes: &[u8]) -> Result<u32, SideloadError> {
        self.take_archive(Arc::new(JsBytesSource::from_vec(zip_bytes.to_vec())))
    }

    /// [`Self::load_entries`] of `payloads`, for the tests.
    #[cfg(test)]
    pub(super) fn take_entries(
        &mut self,
        paths: Vec<String>,
        payloads: Vec<Vec<u8>>,
    ) -> Result<u32, SideloadError> {
        let sources = payloads
            .into_iter()
            .map(|bytes| Arc::new(JsBytesSource::from_vec(bytes)) as Arc<dyn ByteSource>)
            .collect();
        self.take_sources(paths, sources)
    }

    /// Makes `loaded` the game; returns its file count.
    pub(super) fn take_dropped(&mut self, loaded: Sideloaded) -> u32 {
        let Sideloaded { files, fonts, icon } = loaded;
        self.dropped_count = files.len();
        let base = Arc::new(files);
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
    /// `Game.dat` names, or [`Self::set_font`] gave one. A stand-in for Segoe UI
    /// alone does not count: it lacks Japanese and more.
    pub fn has_font(&self, slot: usize) -> bool {
        let runner = self.runner.borrow();
        let fonts = runner.host.fonts.borrow();
        fonts.has_font(slot) && !fonts.stand_in_is_bare(slot)
    }

    /// Why the engine stopped the game on its own, for the page to show; `undefined` for a
    /// game that ended by itself.
    pub fn halted_message(&self) -> Option<String> {
        self.runner
            .borrow()
            .host
            .halted_by()
            .map(|refusal| refusal.to_string())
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
pub(super) const FALLBACK_TITLE: &str = wolf_host::assets::EMPTY_GAME_TITLE;

/// The title `Game.dat` of `files` gives, else [`FALLBACK_TITLE`] when it has a `Game.dat` with
/// an empty title; `None` when it holds no readable `Game.dat`.
pub(super) fn game_title_of(files: &dyn GameFiles) -> Option<String> {
    wolf_host::game_title(files)
        .or_else(|| wolf_host::has_game_dat(files).then(|| FALLBACK_TITLE.to_owned()))
}
