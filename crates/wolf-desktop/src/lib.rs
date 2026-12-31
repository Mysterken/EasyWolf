//! `EasyWolf` desktop runner: the `wolf-desktop` binary is [`run`] with the
//! built-in container formats; a program that adds formats calls [`run`] with
//! its own [`wolf_host::ContainerRegistry`].
//!
//! Usage: `wolf-desktop [OPTIONS] [GAME]` (`--help` lists the options), where `GAME` is a `.zip`, `.7z` or `.rar` archive (read into
//! memory; its saves go to `<name>.saves` beside it) or a game folder of any
//! shape (the `Data` folder is searched for below it). Without an argument
//! the data directory comes from `EASYWOLF_DATA_DIR`, a `Data` folder (or
//! `Data.wolf`) beside the executable, or the probed defaults; with none of
//! them the player stops with an error (a native dialog in a Windows release
//! build), and individual missing assets are replaced by synthetic stand-ins. Characters move in the game's own unit (half tiles in
//! the Sample Game); `EASYWOLF_WHOLE_TILE_STEP=1` moves whole tiles instead
//! (a debug override).
//! `EASYWOLF_LOG` (or `RUST_LOG`) prints the engine's log output to stderr; see
//! the `logger` module for its filters (`vm,var,xfer`, `trace`, `1`, ...).
//! `--renderer` (or `EASYWOLF_RENDERER`) picks the presentation backend: `wgpu`, `software`
//! (softbuffer; `softbuffer` is accepted too), or `auto` (the default: wgpu, falling back to
//! the software presenter).
//!
//! # Public surface
//!
//! `wolf-desktop` is an application crate: its modules (`app`, `shelf`, `options`, `wgpu_presenter`,
//! `audio`, `launch` and the rest) are intentionally private. [`run`] and [`default_window_scale`]
//! are the whole public embedding API, which is why those two functions are all rustdoc lists.
//! The game itself is run by [`wolf_host::EngineHost`]; this crate adds the window, the
//! presenters, the audio output, the input mapping and the launcher shelf around it.

#![deny(missing_docs)]
// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[cfg(test)]
#[path = "../../../test_support/fixtures.rs"]
mod fixtures;

mod app;
mod asset_loader;
mod audio;
mod cpal_out;
mod diagnostics;
mod engine;
mod export_profile;
mod gamepad;
mod icon;
mod input_map;
mod keys_file;
mod launch;
mod library_window;
mod local_time;
mod logger;
mod manifest;
mod midi;
mod options;
mod overlay_pass;
mod pacing_log;
mod pacing_session;
mod pack;
mod pointer_map;
mod ready;
pub use ready::report_failed_start;
mod runtime;
mod settings_keys;
mod shelf;
mod speech;
mod templates;
mod tick_source;
mod timer;
mod ui_feedback;
mod unpack;
mod wgpu_presenter;
mod window_scale;
#[cfg(any(target_os = "linux", test))]
mod x11_libs;

use std::ffi::OsString;
use std::path::PathBuf;

use winit::event_loop::EventLoop;
use wolf_host::ContainerRegistry;

use app::{DesktopApp, PacingSetup, Preferences};
use audio::DesktopAudio;
use options::GAME_PASSPHRASE_ENV;

/// The window size a game of `width` x `height` opens at, as a multiple of its resolution: the
/// way `Game.exe` does it, 2x for a 320x240 game (a 640x480 window) and 1x for the rest.
pub fn default_window_scale(width: u32, height: u32) -> u32 {
    if width <= 320 && height <= 240 { 2 } else { 1 }
}

/// The game as the command line names it, ready to boot.
struct Game {
    loaded: wolf_host::LoadedGame,
    /// The data directory on disk; `None` for an archive or the synthetic game.
    data_dir: Option<PathBuf>,
    window_icon: Option<winit::window::Icon>,
    /// An archive's files, saves folder and fonts.
    archive: Option<Archive>,
    /// The tree the assets of a data directory holding `.wolf` archives were
    /// loaded from, shared with the audio so the sounds inside the archives
    /// play; `None` when the directory has only loose files.
    disk_archives: Option<std::sync::Arc<dyn wolf_host::GameFiles>>,
}

impl Game {
    /// The files the audio reads its sounds from, when they are not all loose
    /// files of `data_dir`: the opened archive, or the loose files and
    /// `.wolf` archives of the data directory as one tree.
    fn audio_files(&self) -> Option<std::sync::Arc<dyn wolf_host::GameFiles>> {
        match &self.archive {
            Some(archive) => Some(archive.files.clone()),
            None => self.disk_archives.clone(),
        }
    }
}

struct Archive {
    files: std::sync::Arc<dyn wolf_host::GameFiles>,
    save_dir: Option<PathBuf>,
    fonts: Vec<Vec<u8>>,
}

/// What a player is told when no game data can be found.
const MISSING_GAME_DATA: &str = "Could not find game data. Please ensure 'Data' folder or 'Data.wolf' is located in the same directory as Game.exe.";

#[cfg(test)]
fn load_game(
    argument: Option<&std::path::Path>,
    registry: &ContainerRegistry,
) -> Result<Game, Box<dyn std::error::Error>> {
    load_game_with(
        argument,
        registry,
        &options::BootFlags::default(),
        &asset_loader::discover_data_dir,
    )
}

/// [`load_game`] with the data directory search as a parameter, so a test can
/// search less than the working directory's probed defaults.
fn load_game_with(
    argument: Option<&std::path::Path>,
    registry: &ContainerRegistry,
    boot: &options::BootFlags,
    discover: &dyn Fn(Option<&std::path::Path>, &ContainerRegistry) -> Option<PathBuf>,
) -> Result<Game, Box<dyn std::error::Error>> {
    match launch::resolve(argument, wolf_host::ArchiveNames::of(registry)) {
        launch::Source::Archive(path) => {
            let wolf_host::zip_files::ZipGame { files, fonts, icon } =
                wolf_host::zip_files::open_archive_game(&path, registry)?;
            let (files, _) = with_library_patches(boot, files);
            let files = wolf_host::use_basic_folder(files, &boot.basic_folders());
            let loaded = wolf_host::AssetLoader::load_from(Some(files.clone()));
            let slug =
                wolf_host::sideload::GameDescriptor::slug_for(&path, true, Some(&loaded.title));
            let save_dir = launch::archive_save_dir(&path, &slug, launch::data_home().as_deref());
            Ok(Game {
                loaded,
                data_dir: None,
                window_icon: icon.as_deref().and_then(icon::icon_from_bytes),
                archive: Some(Archive {
                    files,
                    save_dir,
                    fonts,
                }),
                disk_archives: None,
            })
        }
        launch::Source::Disk(explicit_dir) => {
            // `-f <folder>`: the game is in that folder instead of `Data`.
            // The refusal looks at the folder as named, and at the game folder
            // above it when that is a `Data` folder, before `-f` moves it: the
            // protection's executable stands beside `Data`, not inside.
            if let Some(dir) = &explicit_dir {
                let named_data = dir
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("Data"));
                let parent = dir.parent().filter(|_| named_data);
                let names = wolf_host::ArchiveNames::of(registry);
                if let Some(refusal) = std::iter::once(dir.as_path())
                    .chain(parent)
                    .find_map(|dir| wolf_host::sideload::disk_refusal_reading(dir, names))
                {
                    return Err(refusal.to_string().into());
                }
            }
            let explicit_dir =
                explicit_dir.map(|dir| launch::with_data_folder(dir, boot.data_folder.as_deref()));
            // A folder that was named must hold the game: searching elsewhere
            // would play some other game, or the test fixture.
            if let Some(dir) = &explicit_dir
                && !asset_loader::is_data_dir(dir, registry)
            {
                return Err(MISSING_GAME_DATA.into());
            }
            // No data is an error, never the synthetic checkerboard room: that
            // game is for tests only (`asset_loader::load_from(None)`).
            let Some(data_dir) = discover(explicit_dir.as_deref(), registry) else {
                return Err(MISSING_GAME_DATA.into());
            };
            let (files, patched) =
                with_library_patches(boot, asset_loader::open_files(&data_dir, registry));
            // `-basic` / `-basic2`: the base data comes from another folder.
            let files = wolf_host::use_basic_folder(files, &boot.basic_folders());
            let loaded = wolf_host::AssetLoader::load_from(Some(files.clone()));
            let disk_archives =
                (patched || asset_loader::mounts_archives(&data_dir, registry)).then_some(files);
            let window_icon = icon::discover_window_icon(Some(&data_dir));
            Ok(Game {
                loaded,
                data_dir: Some(data_dir),
                window_icon,
                archive: None,
                disk_archives,
            })
        }
    }
}

/// `files` with the patches the library keeps for the game it was chosen as laid over them, and
/// whether there are any.
fn with_library_patches(
    boot: &options::BootFlags,
    files: std::sync::Arc<dyn wolf_host::GameFiles>,
) -> (std::sync::Arc<dyn wolf_host::GameFiles>, bool) {
    let Some(library) = &boot.library else {
        return (files, false);
    };
    let paths = wolf_host::library::LibraryPaths::in_root(&library.root);
    let store = wolf_host::patches::PatchStore::new(paths.patches_dir);
    if store.enabled_count(&library.slug) == 0 {
        return (files, false);
    }
    (store.with_patches(&library.slug, files), true)
}

/// What a player is told when `refusal` stops the game.
fn refusal_message(refusal: wolf_host::Refusal) -> String {
    if refusal.wants_key() {
        format!("{refusal} Pass it with --game-passphrase <hex> or {GAME_PASSPHRASE_ENV}.")
    } else {
        refusal.to_string()
    }
}

/// Adds the `keys.toml` files the player keeps to the archive parameters of `registry`: the one
/// named on the command line, which must be valid, and those found beside the executable, in the
/// game's folder and in the configuration folder, which are skipped when absent or invalid.
fn registry_with_keys_files(
    registry: &ContainerRegistry,
    explicit: Option<&std::path::Path>,
    game: Option<&std::path::Path>,
) -> Result<(), String> {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(std::path::Path::parent);
    let game_dir = game.and_then(keys_file::game_dir_of);
    let env = |name: &str| std::env::var(name).ok();
    let places = keys_file::SearchPlaces {
        exe_dir,
        game_dir: game_dir.as_deref(),
        env: &env,
        os: keys_file::HostOs::current(),
    };
    if let Some(config) = keys_file::load(explicit, &places)? {
        registry.merge_archive_keys(config);
    }
    Ok(())
}

/// Runs the desktop player with the command line `args` (the program name
/// first, then the game and its options) reading the container formats of
/// `registry`.
///
/// # Errors
///
/// The game cannot be read, or the window cannot be opened.
pub fn run(
    args: impl IntoIterator<Item = OsString>,
    registry: ContainerRegistry,
) -> Result<(), Box<dyn std::error::Error>> {
    logger::init_from_env();
    prepare_interface();
    let args: Vec<OsString> = args.into_iter().collect();
    let for_games = options::game_arguments(&args);
    let command = options::parse_command_line(args, &|name| std::env::var(name).ok())?;
    if command.help {
        print!("{}", options::help_text());
        return Ok(());
    }
    let Some(pack_ui) = run_pack_cli(command.pack)? else {
        return Ok(());
    };
    let registry = match command.game_passphrase {
        Some(key) => registry.with_game_passphrase(wolf_host::parse_game_passphrase(&key)?),
        None => registry,
    };
    registry_with_keys_files(
        &registry,
        command.keys_file.as_deref(),
        command.game.as_deref(),
    )?;
    let registry = std::rc::Rc::new(registry);
    let library = command.boot.library.clone();
    if shows_library(command.game.as_deref(), pack_ui.is_some(), &registry) {
        return show_shelf(pack_ui, &registry, for_games);
    }
    let argument = command.game;
    let game_settings = library
        .as_ref()
        .and_then(options::LibraryGame::settings_file);
    let game = load_game_with(
        argument.as_deref(),
        &registry,
        &command.boot,
        &asset_loader::discover_data_dir,
    )?;
    let audio_files = game.audio_files();
    let Game {
        mut loaded,
        data_dir,
        window_icon: icon,
        archive,
        disk_archives: _,
    } = game;
    if let Some(refusal) = loaded.refusal {
        return Err(refusal_message(refusal).into());
    }
    // `Test_Of_Main`: the game starts as the editor's test play does.
    loaded.system_info.test_play |= command.boot.test_play;
    print_boot_summary(
        &loaded,
        archive.is_some(),
        data_dir.as_deref(),
        argument.as_deref(),
    );

    diagnostics::set_game_folder(data_dir.clone());
    let title = loaded.title.clone();
    wolf_host::crash_report::set_game(Some(title.clone()));
    let fps = loaded.fps;
    let resolution = (loaded.resolution_width, loaded.resolution_height);
    let mut host = engine::desktop_host(loaded, data_dir.as_deref());
    host.set_host_locale(command.pacing.host_locale);
    if command.boot.test_play {
        println!("  Test play:   Test_Of_Main");
    }
    let profile = game_profile(
        argument.as_deref(),
        archive.is_some(),
        data_dir.as_deref(),
        &title,
    );
    attach_saves_and_fonts(&mut host, archive.as_ref(), data_dir.as_deref());
    configure_play(&mut host);
    let mut preferences = settings_of(&profile, game_settings, &title);
    keep_moments(
        &mut preferences.session,
        archive.as_ref(),
        data_dir.as_deref(),
    );
    open_boot_debug_window(
        &mut host,
        &preferences.session,
        command.boot.opens_debug_window(),
    );
    let audio_links = attach_sound(&mut host, &mut preferences.session, data_dir, audio_files);
    let (_timer, timer_note) = raise_timer(&command.pacing);
    let mut app = DesktopApp::new(
        host,
        title,
        icon,
        fps,
        manifest::startup_scale(profile.policy.window(), resolution.0, resolution.1),
        PacingSetup {
            options: command.pacing,
            timer_note,
        },
        preferences,
    );
    app.set_audio_links(audio_links);
    // `--load-state` and `--paused`, once the host has its saves, fonts and audio.
    app.apply_debug_launch(&command.debug)?;
    run_window(app)
}

/// What holds for every window of this program, before one opens.
fn prepare_interface() {
    // The language the menus follow while the settings leave it to the system.
    wolf_text::set_system_language(&sys_locale::get_locale().unwrap_or_default());
    // A monitor, whatever its size, is not a phone: the interface (the settings, the library and
    // the HUD) is laid out for a desktop, before the shelf or the game opens a window.
    wolf_host_ui::slint_overlay::set_ui_preset(wolf_host_ui::slint_overlay::UiPreset::Desktop);
}

/// Runs the game's window until it closes. A game the engine stopped on its own closes with the
/// reason.
fn run_window(mut app: DesktopApp) -> Result<(), Box<dyn std::error::Error>> {
    event_loop()?.run_app(&mut app)?;
    match app.halted_by() {
        Some(refusal) => Err(refusal_message(refusal).into()),
        None => Ok(()),
    }
}

/// Raises the timer resolution as `pacing` asks, and says how it stands. The first value is held
/// until the window closes: the resolution goes back when it drops. Prints the pacing and the timer.
fn raise_timer(pacing: &options::PacingOptions) -> (timer::TimerResolution, String) {
    let timer = timer::TimerResolution::raise(pacing.timer_mode());
    let note = if pacing.auto_sharpens_timer() {
        // The window raises it, once it knows the ticks are on the timer.
        "settled with the tick source".to_owned()
    } else {
        timer.describe(pacing.timer_mode())
    };
    println!("  Pacing:      {}", pacing.summary());
    println!("  Timer:       {note}");
    (timer, note)
}

/// The player's settings of the game of `profile`: the file they are kept in and the session that
/// edits them under the manifest's policy, set up for a desktop. Says where both come from.
/// `game_file` holds the game's own settings, laid over the player's.
fn settings_of(
    profile: &manifest::GameProfile,
    game_file: Option<PathBuf>,
    title: &str,
) -> Preferences {
    let store = wolf_host::preferences::SettingsStore::new(profile.settings_path.clone());
    if let Some(manifest) = &profile.manifest {
        println!(
            "  Manifest:    {} ({})",
            manifest.display(),
            profile.policy.preset().name()
        );
    }
    println!("  Settings:    {}", store.path().display());
    let mut settings = profile.load_settings();
    if let Some(file) = &game_file {
        println!("  Game's own:  {}", file.display());
        settings = wolf_host::PlayerSettings::load_override(&settings, file);
    }
    let mut session = wolf_host_ui::SettingsSession::with_policy(settings, profile.policy.clone());
    if let Some(file) = &game_file {
        let game_id = file
            .file_stem()
            .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        session.set_context(
            wolf_host_ui::SettingsContext::Game {
                title: title.to_owned(),
                game_id,
            },
            true,
        );
    }
    // A keyboard is behind the window: the header of the modal hints at its Back key.
    session.set_show_key_hints(true);
    // The overlay's text is drawn in the OS's own UI face, the 8 x 8 font where there is none.
    session.set_font(wolf_host::FontLibrary::system_ui_font());
    Preferences {
        session,
        store,
        game_file,
    }
}

/// The pack manifest of the game being launched and what it decides ([`manifest::GameProfile`]):
/// it is looked for in the game's folder (`argument`, unless it is an archive), beside the data
/// directory and beside the executable.
fn game_profile(
    argument: Option<&std::path::Path>,
    from_archive: bool,
    data_dir: Option<&std::path::Path>,
    title: &str,
) -> manifest::GameProfile {
    let game_root = argument
        .filter(|_| !from_archive)
        .and_then(keys_file::game_dir_of);
    let exe = std::env::current_exe().ok();
    let places = manifest::Places {
        game_root: game_root.as_deref(),
        data_dir,
        exe_dir: exe.as_deref().and_then(std::path::Path::parent),
    };
    manifest::GameProfile::discover(
        &places,
        manifest::embedded_manifest_of_current_exe(),
        title,
        wolf_host::preferences::default_settings_path(),
    )
}

/// `--pack GAME --targets ...` builds at once and ends (`None`); `--pack` without them opens
/// the shelf on its Export sheet (the command is returned for it).
fn run_pack_cli(
    pack: Option<options::PackCommand>,
) -> Result<Option<Option<options::PackCommand>>, Box<dyn std::error::Error>> {
    if let Some(command) = &pack
        && let (Some(game), Some(targets)) = (&command.game, &command.targets)
    {
        let request = pack_request(game.clone(), targets.clone(), command)?;
        pack::run_cli(&request, template_cache())?;
        return Ok(None);
    }
    Ok(Some(pack))
}

/// Shows the library, where the player chooses games to play until the window is closed: each
/// runs as a program of its own with `options`.
fn show_shelf(
    pack_ui: Option<options::PackCommand>,
    registry: &std::rc::Rc<ContainerRegistry>,
    options: Vec<OsString>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop = event_loop()?;
    let root = shelf::library_root(
        std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(std::path::Path::parent),
        launch::data_home().as_deref(),
    );
    let Some(root) = root else {
        return Err(MISSING_GAME_DATA.into());
    };
    // The settings the player edits on the shelf are the file the games read.
    let store =
        wolf_host::preferences::SettingsStore::new(wolf_host::preferences::default_settings_path());
    shelf::run(
        &mut event_loop,
        shelf::disk_library(root, std::rc::Rc::clone(registry)),
        store,
        pack_ui,
        library_releases(manifest::embedded_manifest_of_current_exe().is_some()),
        options,
    )
}

/// How the library looks for a newer release: not at all in a packaged game (an executable with a
/// distribution profile of its own), which says nothing of this program's releases. A game
/// started directly shows no library, so nothing is asked for it either.
fn library_releases(packaged: bool) -> Option<shelf::Releases> {
    (!packaged).then(shelf::Releases::system)
}

/// The boot log's summary of the game: where it comes from, what is synthetic, its title,
/// resolution, frame rate, map and spawn point.
fn print_boot_summary(
    loaded: &wolf_host::LoadedGame,
    from_archive: bool,
    data_dir: Option<&std::path::Path>,
    argument: Option<&std::path::Path>,
) {
    println!("Booting EasyWolf Desktop...");
    match (from_archive, data_dir) {
        (true, _) => println!(
            "  Archive:     {}",
            argument.map_or_else(String::new, |path| path.display().to_string())
        ),
        (false, Some(dir)) => println!("  Data:        {}", dir.display()),
        (false, None) => println!("  Data:        none found"),
    }
    if !loaded.synthetic.is_empty() {
        println!("  Synthetic:   {}", loaded.synthetic.join(", "));
    }
    println!("  Title:       {}", loaded.title);
    println!(
        "  Resolution:  {}x{}",
        loaded.resolution_width, loaded.resolution_height
    );
    println!("  Target FPS:  {}", loaded.fps);
    println!(
        "  Map size:    {}x{} (layers: {})",
        loaded.map.width, loaded.map.height, loaded.map.layer_count
    );
    println!(
        "  Events:      {} ({} character sheets loaded)",
        loaded.map.events.len(),
        loaded.event_textures.len()
    );
    println!(
        "  Spawn point: ({}, {})",
        loaded.player_start.0, loaded.player_start.1
    );
}

/// The saves folder and the fonts: an archive's saves folder (when it has a writable one)
/// and fonts with the system's, or the fonts of the data directory.
fn attach_saves_and_fonts(
    host: &mut wolf_host::EngineHost,
    archive: Option<&Archive>,
    data_dir: Option<&std::path::Path>,
) {
    match archive {
        Some(archive) => {
            if let Some(dir) = &archive.save_dir {
                println!("  Saves:       {}", dir.display());
                let history = wolf_host::save_history::SaveHistory::of_saves_folder(dir)
                    .at_utc_offset(engine::local_utc_offset_now());
                host.set_game_folder(std::rc::Rc::new(
                    wolf_host::DiskGameFolder::with_data(dir, host.files.clone())
                        .keeping_history(history),
                ));
            } else {
                println!("  Saves:       none (no writable folder; the game runs unsaved)");
            }
            host.add_fonts_of_game_and_system(archive.fonts.iter().cloned());
        }
        None => wolf_host::library::load_game_fonts(host, data_dir),
    }
    println!("  Fonts:       {}", fonts_summary(host));
}

/// `Use_Debug_Window` in test play: the debug window opens at once, unless the pack has no
/// Developer HUD.
fn open_boot_debug_window(
    host: &mut wolf_host::EngineHost,
    session: &wolf_host_ui::SettingsSession,
    asked: bool,
) {
    if asked && session.hud_allowed() {
        host.hud_key(wolf_render::HudKey::Engine);
    }
}

/// Gives "Save anywhere" the folder of the game's moments, beside its saves; a game that runs
/// unsaved has none.
fn keep_moments(
    session: &mut wolf_host_ui::SettingsSession,
    archive: Option<&Archive>,
    data_dir: Option<&std::path::Path>,
) {
    use wolf_host::moments::MomentFolder;
    let folder = match archive {
        Some(archive) => archive.save_dir.as_deref().map(MomentFolder::beside),
        None => data_dir
            .and_then(wolf_host::library::game_folder)
            .map(MomentFolder::of_game_folder),
    };
    session.set_moment_files(folder.map(|folder| Box::new(folder) as _));
}

/// A new run rolls new numbers (tests keep the default seed), and the hero moves by the
/// game's own unit (half tiles in the Sample Game), unless the debug override asks for whole
/// tiles.
fn configure_play(host: &mut wolf_host::EngineHost) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events
        .world
        .set_random(wolf_core::SeededRandom::new(seed));
    let whole_tiles = std::env::var_os(engine::WHOLE_TILE_STEP_VAR).is_some_and(|v| v == "1");
    let half_tiles = engine::configure_step_unit(host, whole_tiles);
    if whole_tiles {
        println!(
            "  Movement:    whole tiles ({}=1)",
            engine::WHOLE_TILE_STEP_VAR
        );
    } else if half_tiles {
        println!("  Movement:    the game's unit (half tiles)");
    } else {
        println!("  Movement:    the game's unit (whole tiles)");
    }
}

/// The game's sound and voice, at the player's volumes. The device opens on its own thread while
/// the window and the GPU come up: the probe and the UI voice reach the window through the links
/// returned, once it is open.
fn attach_sound(
    host: &mut wolf_host::EngineHost,
    session: &mut wolf_host_ui::SettingsSession,
    data_dir: Option<PathBuf>,
    audio_files: Option<std::sync::Arc<dyn wolf_host::GameFiles>>,
) -> audio::OutputLinks {
    let audio = desktop_audio(data_dir, audio_files);
    let links = audio.links();
    host.set_audio(session.wrap_audio(Box::new(audio)));
    host.set_speech_engine(session.wrap_speech(engine::system_speech()));
    links
}

/// The desktop's audio: the default output device (opened on a background thread), the sounds
/// of `audio_files` when they are not all loose files of `data_dir`, and the SoundFont found.
fn desktop_audio(
    data_dir: Option<PathBuf>,
    audio_files: Option<std::sync::Arc<dyn wolf_host::GameFiles>>,
) -> DesktopAudio {
    let audio = DesktopAudio::open_in_background(data_dir);
    let audio = match audio_files {
        Some(files) => audio.with_files(files),
        None => audio,
    };
    println!(
        "  Audio:       {}",
        if audio.has_output() {
            "default output device"
        } else if audio.is_opening() {
            "default output device (opening in the background)"
        } else {
            "none (silent)"
        }
    );
    match audio.soundfont_source() {
        Some(source) => println!("  SoundFont:   {source}"),
        None => println!("  SoundFont:   none (MIDI music skipped)"),
    }
    audio
}

/// The folder the release templates are cached in, when the system has one.
fn template_cache() -> Option<PathBuf> {
    templates::cache_root(templates::CacheOs::current(), &|name| {
        std::env::var(name).ok()
    })
}

/// The request `--pack GAME --targets ...` makes: the game must be a folder, or a `.zip`, `.7z` or
/// `.rar` archive, with a game in it. The other flags come from `command`.
fn pack_request(
    game: PathBuf,
    targets: Vec<pack::Target>,
    command: &options::PackCommand,
) -> Result<pack::PackRequest, String> {
    let info = pack::inspect(&game)?;
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    Ok(pack::PackRequest {
        out: command
            .out
            .clone()
            .unwrap_or_else(|| pack::default_out_dir(&info.root, &info.safe_name, home.as_deref())),
        game,
        title: None,
        targets,
        compress: command.compress,
        arch: command.arch,
        source: match &command.template_dir {
            Some(dir) => templates::Source::Dir(dir.clone()),
            None => templates::Source::Release {
                tag: command.release_tag.clone(),
            },
        },
        android_key: command.android_key.clone(),
        soundfont: command.soundfont.clone(),
        creator_key: pack::creator_key_path(launch::data_home().as_deref()),
        config: command.config.clone(),
        preset: command.preset,
        manifest: None,
        embed_config: command.embed_config,
        include_saves: command.include_saves,
    })
}

/// Whether the run shows the library: no game is named, and `--pack` asks for it or there is
/// none to be found. A game opened by its path just plays and ends.
fn shows_library(
    game: Option<&std::path::Path>,
    packing: bool,
    registry: &ContainerRegistry,
) -> bool {
    game.is_none() && (packing || needs_shelf(registry))
}

/// Whether there is no game to play at all, so the shelf is what the player should see: no
/// `EASYWOLF_DATA_DIR`, and no `Data` folder or `Data.wolf` where the player looks.
fn needs_shelf(registry: &ContainerRegistry) -> bool {
    std::env::var_os(asset_loader::DATA_DIR_ENV).is_none()
        && asset_loader::discover_data_dir(None, registry).is_none()
}

/// The window system's event loop. On Linux it is X11's whenever there is an X server to talk to
/// (`DISPLAY`): `WSLg`'s Wayland compositor drops its socket (`Broken pipe`) while a window is
/// being resized, which `XWayland` survives. Without `DISPLAY` winit chooses as it always did, as
/// it does when an X11 keyboard library is missing and there is a Wayland session ([`x11_libs`]).
fn event_loop() -> Result<EventLoop<()>, Box<dyn std::error::Error>> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut builder = EventLoop::builder();
    #[cfg(target_os = "linux")]
    {
        use winit::platform::x11::EventLoopBuilderExtX11;
        if x11_libs::use_x11()? {
            builder.with_x11();
        }
    }
    Ok(builder.build()?)
}

/// The fonts text is drawn with, for the boot log: each slot's family, the
/// fallback's, or the built-in bitmap font when none was found.
fn fonts_summary(host: &wolf_host::EngineHost) -> String {
    let fonts = host.fonts.borrow();
    let mut loaded: Vec<String> = fonts
        .loaded_slots()
        .into_iter()
        .map(|slot| format!("{slot}: {}", fonts.font_name(slot).unwrap_or("?")))
        .collect();
    if let Some(name) = fonts.fallback_name() {
        loaded.push(format!("fallback: {name}"));
    }
    if loaded.is_empty() {
        format!(
            "none found for \"{}\" (built-in bitmap font)",
            host.font_name(0)
        )
    } else {
        loaded.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_started_directly_shows_no_library_and_so_asks_nothing() {
        let registry = ContainerRegistry::default();
        assert!(!shows_library(
            Some(std::path::Path::new("stand-in")),
            false,
            &registry
        ));
        assert!(shows_library(None, true, &registry), "--pack shows it");
    }

    #[test]
    fn a_packaged_game_looks_for_no_release() {
        assert!(library_releases(true).is_none());
        assert!(library_releases(false).is_some());
    }
    use pretty_assertions::assert_eq;
    use wolf_host::sideload::test_support::zip;
    use wolf_host::stub_container::{container, registry as stub_registry};

    #[test]
    fn small_games_open_at_twice_their_size_and_the_rest_at_once() {
        assert_eq!(default_window_scale(320, 240), 2);
        assert_eq!(default_window_scale(640, 480), 1);
        assert_eq!(default_window_scale(800, 600), 1);
        assert_eq!(default_window_scale(1280, 720), 1);
    }

    #[test]
    fn an_explicit_keys_file_is_merged_and_a_missing_or_broken_one_stops_start_up() {
        let root = std::env::temp_dir().join(format!("easywolf-keys-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let good = root.join("good.toml");
        std::fs::write(&good, "v8_350_salts = [\"000102\"]\n").unwrap();
        let broken = root.join("broken.toml");
        std::fs::write(&broken, "v8_350_salts = [\"zz\"]\n").unwrap();

        let registry = ContainerRegistry::builtin();
        registry_with_keys_files(&registry, None, None).unwrap();
        registry_with_keys_files(&registry, Some(&good), None).unwrap();
        assert!(registry.has_custom_archive_keys());

        let error =
            registry_with_keys_files(&registry, Some(&root.join("none.toml")), None).unwrap_err();
        assert!(error.contains("none.toml"), "{error}");
        let error = registry_with_keys_files(&registry, Some(&broken), None).unwrap_err();
        assert!(
            error.contains("broken.toml") && error.contains("line 1"),
            "{error}"
        );
        assert!(!error.contains("zz"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn fixture_game_dat() -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap()
    }

    #[test]
    fn a_zip_argument_boots_from_memory_with_its_title_and_fonts() {
        let root = std::env::temp_dir().join(format!("easywolf-main-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Sample Game.zip");
        std::fs::write(
            &path,
            zip(&[
                (b"Sample/Data/BasicData/Game.dat", &fixture_game_dat(), true),
                (b"Sample/Data/MapData/a.mps", b"map", true),
                (b"Sample/Font.ttf", b"font", true),
            ]),
        )
        .unwrap();

        let game = load_game(Some(&path), &ContainerRegistry::builtin()).unwrap();
        assert_eq!(game.loaded.title, "EasyWolf Blank Project");
        assert_eq!(game.data_dir, None);
        let archive = game.archive.expect("an archive");
        assert_eq!(archive.fonts, vec![b"font".to_vec()]);
        assert_eq!(archive.save_dir, Some(root.join("Sample Game.saves")));
        assert!(archive.files.read("MapData/a.mps").is_some());
        assert!(archive.files.read("Sample/Font.ttf").is_none());

        // A zip that cannot be read is an error, not a synthetic game.
        let junk = root.join("junk.zip");
        std::fs::write(&junk, b"nope").unwrap();
        assert!(load_game(Some(&junk), &ContainerRegistry::builtin()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_7z_or_rar_argument_boots_from_memory_with_its_title_and_fonts() {
        use wolf_host::archive_fixtures::{rar5, sevenz};
        let root = std::env::temp_dir().join(format!("easywolf-main-7z-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let files = [
            ("Sample/Data/BasicData/Game.dat", fixture_game_dat()),
            ("Sample/Data/MapData/a.mps", b"map".to_vec()),
            ("Sample/Font.ttf", b"font".to_vec()),
        ];
        for (name, bytes) in [
            ("Sample Game.7z", sevenz(&files, true)),
            ("Sample Game.rar", rar5(&files, true)),
        ] {
            let path = root.join(name);
            std::fs::write(&path, bytes).unwrap();
            let game = load_game(Some(&path), &ContainerRegistry::builtin())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(game.loaded.title, "EasyWolf Blank Project", "{name}");
            assert_eq!(game.data_dir, None, "{name}");
            let archive = game.archive.expect("an archive");
            assert_eq!(archive.fonts, vec![b"font".to_vec()], "{name}");
            assert_eq!(
                archive.save_dir,
                Some(root.join("Sample Game.saves")),
                "{name}"
            );
            assert!(archive.files.read("MapData/a.mps").is_some(), "{name}");
        }

        // An archive that cannot be read is an error, not a synthetic game.
        for name in ["junk.7z", "junk.rar"] {
            let junk = root.join(name);
            std::fs::write(&junk, b"nope").unwrap();
            assert!(
                load_game(Some(&junk), &ContainerRegistry::builtin()).is_err(),
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_without_game_data_is_an_error_not_a_synthetic_game() {
        let folder = Folder::new("no-data");
        folder.write("readme.txt", b"not a game");
        // Searches only the folder itself: the working directory's probed
        // defaults hold the blank project fixture when the tests run.
        let only_explicit = |explicit: Option<&std::path::Path>, registry: &ContainerRegistry| {
            explicit
                .filter(|dir| asset_loader::is_data_dir(dir, registry))
                .map(std::path::Path::to_path_buf)
        };

        let error = load_game_with(
            Some(&folder.0),
            &ContainerRegistry::builtin(),
            &options::BootFlags::default(),
            &only_explicit,
        )
        .err()
        .expect("a folder without Data or Data.wolf is not a game");
        assert_eq!(error.to_string(), MISSING_GAME_DATA);
        assert!(error.to_string().contains("'Data' folder or 'Data.wolf'"));
    }

    #[test]
    fn a_pro_game_with_renamed_archives_is_refused_by_its_folder_or_its_data_folder() {
        let folder = Folder::new("pro-renamed");
        folder.write("GamePro.exe", b"MZ");
        folder.write("Data/BasicData.data", b"x");
        folder.write("Data/MapData.data", b"x");
        let message = wolf_host::Refusal::Protected.to_string();
        for named in [folder.0.clone(), folder.0.join("Data")] {
            let error = load_game(Some(&named), &ContainerRegistry::builtin())
                .err()
                .expect("a Pro game is refused");
            assert_eq!(error.to_string(), message, "{}", named.display());
        }
    }

    #[test]
    fn a_named_folder_without_game_data_never_falls_back_to_another_game() {
        let folder = Folder::new("named-empty");
        folder.write("readme.txt", b"not a game");
        let any_game = |_: Option<&std::path::Path>, _: &ContainerRegistry| {
            Some(PathBuf::from("somewhere/else"))
        };
        let error = load_game_with(
            Some(&folder.0),
            &ContainerRegistry::builtin(),
            &options::BootFlags::default(),
            &any_game,
        )
        .err()
        .expect("the named folder holds no game");
        assert_eq!(error.to_string(), MISSING_GAME_DATA);
    }

    #[test]
    fn the_data_folder_flag_loads_the_game_from_that_folder() {
        let folder = Folder::new("data-flag");
        folder.write("Data/BasicData/Game.dat", &fixture_game_dat());
        folder.write("Data2/BasicData/Game.dat", &fixture_game_dat());
        let boot = options::BootFlags {
            data_folder: Some("Data2".to_owned()),
            ..options::BootFlags::default()
        };
        let any = |explicit: Option<&std::path::Path>, _: &ContainerRegistry| {
            explicit.map(std::path::Path::to_path_buf)
        };
        let load = |boot: &options::BootFlags| {
            load_game_with(Some(&folder.0), &ContainerRegistry::builtin(), boot, &any).unwrap()
        };
        let swapped = load(&boot);
        assert_eq!(swapped.data_dir, Some(folder.0.join("Data2")));
        let plain = load(&options::BootFlags::default());
        assert_eq!(plain.data_dir, Some(folder.0.join("Data")));
    }

    #[test]
    fn folders_with_data_or_a_container_in_it_load_cleanly() {
        let with_data = Folder::new("has-data");
        with_data.write("Data/BasicData/Game.dat", &fixture_game_dat());
        let game = load_game(Some(&with_data.0), &ContainerRegistry::builtin()).unwrap();
        assert_eq!(game.data_dir, Some(with_data.0.join("Data")));
        assert_eq!(game.loaded.title, "EasyWolf Blank Project");
        assert!(
            game.audio_files().is_none(),
            "a folder of loose files has no container to play sounds from"
        );

        let with_container = Folder::new("has-container");
        with_container.write("Data/BasicData/Game.dat", &fixture_game_dat());
        with_container.write("Data/SE.stub", &container(&[("MapData/a.mps", b"map")]));
        let game = load_game(Some(&with_container.0), &stub_registry()).unwrap();
        assert_eq!(game.data_dir, Some(with_container.0.join("Data")));
        assert_eq!(game.loaded.title, "EasyWolf Blank Project");
        assert!(game.audio_files().is_some());
    }

    #[test]
    fn a_refusal_that_a_key_could_lift_says_how_to_give_it() {
        let protected = refusal_message(wolf_host::Refusal::Protected);
        assert!(protected.starts_with("This game uses WOLF RPG Editor Pro protection"));
        assert!(!protected.contains("--game-passphrase"));
        let needs = refusal_message(wolf_host::Refusal::NeedsKey);
        assert!(needs.contains("--game-passphrase") && needs.contains("EASYWOLF_GAME_PASSPHRASE"));
    }

    #[test]
    fn a_folder_argument_finds_the_nested_data_directory() {
        let root = std::env::temp_dir().join(format!("easywolf-main-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let basic = root.join("Release/Game/Data/BasicData");
        std::fs::create_dir_all(&basic).unwrap();
        std::fs::write(basic.join("Game.dat"), fixture_game_dat()).unwrap();

        let game = load_game(Some(&root), &ContainerRegistry::builtin()).unwrap();
        assert_eq!(game.data_dir, Some(root.join("Release/Game/Data")));
        assert_eq!(game.loaded.title, "EasyWolf Blank Project");
        assert!(game.archive.is_none());
        assert!(
            game.audio_files().is_none(),
            "a loose game's audio reads the disk, as it always did"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A game folder under the temp folder, removed on drop.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "easywolf-main-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The audio of the game that `load_game` opens at `root`, as `run` builds it
    /// (without a device), reading the containers of [`wolf_host::stub_container`].
    fn audio_of(root: &std::path::Path) -> DesktopAudio {
        let game = load_game(Some(root), &stub_registry()).unwrap();
        let audio = DesktopAudio::silent(game.data_dir.clone());
        match game.audio_files() {
            Some(files) => audio.with_files(files),
            None => audio,
        }
    }

    #[test]
    fn a_data_folder_with_containers_plays_the_sounds_inside_them() {
        use audio::tests::wav;
        let folder = Folder::new("container-sounds");
        folder.write("Data/BasicData/Game.dat", &fixture_game_dat());
        folder.write(
            "Data/BGM.stub",
            &container(&[("Theme.wav", &wav(1, 8000, &[0; 8]))]),
        );
        folder.write(
            "Data/SE.stub",
            &container(&[("Step.wav", &wav(2, 22050, &[0, 5, -5, 0]))]),
        );

        let audio = audio_of(&folder.0);
        let theme = audio.decode("BGM/theme.wav", "BGM").expect("BGM.stub");
        assert_eq!((theme.channels, theme.sample_rate), (1, 8000));
        let step = audio.decode(r"SE\Step.wav", "SE").expect("SE.stub");
        assert_eq!((step.channels, step.sample_rate), (2, 22050));
        assert!(audio.decode("SE/Nope.wav", "SE").is_none());
    }

    #[test]
    fn a_loose_sound_wins_over_a_container_entry_of_the_same_name() {
        use audio::tests::wav;
        let folder = Folder::new("loose-wins");
        folder.write("Data/BasicData/Game.dat", &fixture_game_dat());
        folder.write(
            "Data/BGM.stub",
            &container(&[
                ("Theme.wav", &wav(1, 8000, &[0; 8])),
                ("Only.wav", &wav(1, 8000, &[0; 8])),
            ]),
        );
        folder.write("Data/bgm/THEME.wav", &wav(1, 11025, &[0; 8]));

        let audio = audio_of(&folder.0);
        let theme = audio.decode("BGM/Theme.wav", "BGM").expect("decodes");
        assert_eq!(theme.sample_rate, 11025, "the loose file");
        let only = audio.decode("BGM/Only.wav", "BGM").expect("decodes");
        assert_eq!(only.sample_rate, 8000, "the container's file");
    }
}
