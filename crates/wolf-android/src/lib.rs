//! `EasyWolf` Android front end: [`wolf_host::EngineHost`] in a
//! `NativeActivity`, drawn into the activity's window by the GPU (`wgpu`, with
//! softbuffer as the fallback; see [`presenter`]) and played with an on-screen
//! gamepad.
//!
//! The `NativeActivity` loads `libmain.so` and calls `android_main`, which is
//! `run` with the built-in container formats (the default `entry` feature);
//! an app that adds formats calls `run` with its own
//! [`wolf_host::ContainerRegistry`]. Off Android the crate builds as a plain
//! library so its input, scaling and lifecycle logic run under `cargo test`.
//!
//! # The app's name, icon and package id
//!
//! The blank app (packaged with no game; it lists the games added through the system's file
//! picker, which are copied into the app's own storage; its only permission is `VIBRATE`) is
//! named `EasyWolf`, has the generic icon and the id `com.easywolf.engine.restricted`: these are the files
//! committed here (`res/values/strings.xml`, the `res/mipmap-*` icons, the `package` line of
//! `Cargo.toml`). Build every APK with `tools/package_apk.py`: it adds the `classes.dex` of the
//! Java activity (`java/`) that `cargo apk build` leaves out, and without it the app does not
//! start.
//!
//! An APK packaged with a game by `tools/package_apk.py` takes the game's own identity for the
//! build and puts the files back afterwards: its title (from `Game.dat`) as the name, the icon
//! of the `Game.exe` beside its `Data` folder (scaled by whole factors into the adaptive-icon
//! layers; the runtime's stock icon and any unreadable one give the generic icon instead), and
//! the id `com.easywolf.game.<folder>_<hash>`, which is the same on every build of a game and
//! differs between games, so two games install side by side and a rebuild installs over the old
//! one. The id also names the app's private storage, where a packaged game saves (the app's
//! `files` folder; the blank app's library saves in `Saves/<game>` below it), and its folder on
//! shared storage (`Android/data/<id>/files`): a game's saves stay with its id.
//!
//! **The generic icon is a placeholder**: a wolf head drawn in code by
//! `tools/make_android_icon.py`. A designed icon is to replace it: PNGs of the same names dropped
//! into `res/` (`mipmap-<density>/ic_launcher.png`, `ic_launcher_foreground.png` and
//! `ic_launcher_monochrome.png`) replace the generated ones.
//!
//! # The storage flavour
//!
//! `tools/package_apk.py --blank --storage` builds the same app with the `all-files` feature and
//! one more permission, `MANAGE_EXTERNAL_STORAGE` (All files access), as `EasyWolf` with the
//! id `com.easywolf.engine`; the default (restricted) build is `com.easywolf.engine.restricted`, so
//! the two install side by side. The default
//! build never holds the permission. For now the storage flavour only asks whether the access is
//! granted (`all_files`, logged) and keeps the restricted library root either way.

#![cfg_attr(not(test), deny(missing_docs))]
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

#[cfg(target_os = "android")]
mod aaudio_raw;
pub mod adpf;
#[cfg(feature = "all-files")]
pub mod all_files;
pub mod app;
pub mod audio;
#[cfg(target_os = "android")]
mod cpu_floor;
pub mod diagnostics;
pub mod files;
pub mod gpu;
pub mod gpu_layout;
pub mod haptics;
pub mod hardware_keys;
pub mod hud;
pub mod input;
#[cfg(target_os = "android")]
mod jni_picker;
#[cfg(target_os = "android")]
mod jni_speech;
pub mod key_capture;
pub mod launcher_scene;
#[cfg(test)]
mod library_tests;
pub mod location;
pub mod logger;
pub mod memory;
pub mod midi;
pub mod out_stream;
mod pad_images;
pub mod platform;
pub mod preferences;
pub mod presenter;
pub mod reopen;
pub mod shortcuts;
pub mod soundfonts;
pub mod speech;
pub mod system_ui;
mod vsync_clock;

pub use wolf_host::{importer, library, picker, saves_jobs};

#[cfg(target_os = "android")]
mod entry {
    use std::error::Error;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use winit::event_loop::EventLoop;
    use winit::platform::android::EventLoopBuilderExtAndroid;
    use winit::platform::android::activity::AndroidApp;

    use crate::app::MobileApp;
    use crate::files::{
        ApkFiles, Boot, app_folders, bundled_policy, decide_boot, find_sideloaded_data,
        font_files_in, game_passphrase_file, hide_from_media_scanner, keys_file, library_root,
        patches_dir, read_archive_keys, read_game_passphrase, settings_file, soundfonts_dir,
    };
    use crate::jni_picker::JniPicker;
    use crate::jni_speech::JniSpeech;
    use crate::library::{DiskLibrary, LibraryPaths, SessionSetup, holds_a_game, start_session};
    use crate::location::{AppFolders, LibraryLocation};
    use crate::midi::{AppAsset, SoundFontPlan};
    use crate::picker::Picker;
    use crate::platform::AndroidPlatform;
    use crate::speech::AndroidSpeech;
    use wolf_host::ContainerRegistry;
    use wolf_host::pack_config::{SettingsPolicy, TargetPlatform};

    /// The app's one game, read from `files` (`data_dir` its sideloaded
    /// `Data` folder, if that is where they are) and saving in the app's
    /// private storage, under `policy` (its pack manifest's, or unpackaged).
    fn single_game(
        app: &AndroidApp,
        files: std::sync::Arc<dyn wolf_host::GameFiles>,
        data_dir: Option<&Path>,
        key_file: Option<&Path>,
        policy: SettingsPolicy,
    ) -> Result<MobileApp, String> {
        let fonts = data_dir
            .and_then(Path::parent)
            .map(font_files_in)
            .unwrap_or_default();
        let saves = app.internal_data_path();
        let session = start_session(
            SessionSetup {
                files: Some(files),
                data_dir,
                fonts,
                save_folder: saves.as_deref(),
                with_audio: true,
                key_file,
                extra_soundfont_dirs: Vec::new(),
            },
            &AndroidPlatform::new(SoundFontPlan::from_environment(None, None, None))
                .with_locale(app.config().language().as_deref()),
        )?;
        let mut mobile = MobileApp::new(session.host, session.fps);
        mobile.set_audio_control(session.audio);
        // Before the settings are read (`configure_mobile`): they are read under the policy.
        mobile.set_policy(policy);
        mobile.keep_moments(session.saves.as_deref());
        Ok(mobile)
    }

    /// Where the library lives: the shared folder in the storage build, else the app's folders.
    #[cfg_attr(not(feature = "all-files"), allow(unused_variables))]
    fn library_location(
        app: &AndroidApp,
        app_folders: AppFolders,
        picker: Option<&dyn Picker>,
    ) -> Box<dyn LibraryLocation> {
        #[cfg(feature = "all-files")]
        {
            use crate::all_files::SystemAccess;
            use crate::location::{SharedFolder, shared_root_in};

            let root = picker
                .and_then(|picker| picker.external_storage_path())
                .as_deref()
                .and_then(shared_root_in);
            log::info!("Shared folder root: {root:?}");
            Box::new(SharedFolder::new(
                app_folders,
                root,
                Box::new(SystemAccess::new(app)),
            ))
        }
        #[cfg(not(feature = "all-files"))]
        Box::new(app_folders)
    }

    pub fn run(app: AndroidApp, registry: ContainerRegistry) -> Result<(), Box<dyn Error>> {
        let external = app.external_data_path();
        let internal = app.internal_data_path();
        if let Some(internal) = &internal {
            crate::gpu::set_pipeline_folder(internal.join("pipelines"));
        }
        let key_file = load_keys(&registry, external.as_deref(), internal.as_deref());
        let registry = Rc::new(registry);
        #[cfg(feature = "all-files")]
        log::info!("All files access: {:?}", crate::all_files::query(&app));
        let app_folders = app_folders(external.as_deref(), internal.as_deref());
        create_games_dir(&app_folders);
        // The games' images and sounds stay out of the gallery; the marker covers `Games` and
        // `Soundfonts` below it. A failure is logged, never fatal.
        hide_from_media_scanner(external.as_deref());
        // The picker also tells the external storage folder, so it is made before the library.
        let picker = open_picker(&app);
        let location = library_location(
            &app,
            app_folders,
            picker.as_deref().map(|picker| picker as &dyn Picker),
        );
        // The shared folder and its marker, when All files access is already granted.
        location.prepare();
        let legacy = find_sideloaded_data(external.as_deref());
        let bundled = ApkFiles::open(app.asset_manager());
        // The legacy folder only boots directly when no game is installed.
        // Asked without listing the library, which the start must not wait for.
        let installed =
            bundled.is_none() && legacy.is_some() && holds_a_game(&location.game_dirs());
        let platform = android_platform(
            &app,
            picker.as_deref(),
            external.as_deref(),
            internal.as_deref(),
        );
        let launcher = |location: Box<dyn LibraryLocation>, legacy| {
            log::info!(
                "Game library: {:?} ({})",
                location.game_dirs(),
                location.describe()
            );
            MobileApp::launcher(Box::new(DiskLibrary {
                location,
                key_file: key_file.clone(),
                legacy,
                paths: app.internal_data_path().map(|private| {
                    let root = library_root(external.as_deref(), internal.as_deref())
                        .unwrap_or(private.as_path());
                    LibraryPaths::under(root, &private)
                }),
                with_audio: true,
                registry: registry.clone(),
                platform: platform.clone(),
                patches: patches_dir(external.as_deref(), internal.as_deref())
                    .map(wolf_host::PatchStore::new),
            }))
        };
        let boot = decide_boot(bundled.is_some(), legacy.clone(), usize::from(installed));
        let single = match boot {
            Boot::Bundled => {
                log::info!("Game data: APK assets");
                let Some(apk) = bundled else { return Ok(()) };
                // The creator's `assets/easywolf.toml`, read before the archives are mounted.
                let policy = bundled_policy(&apk);
                log::info!("Pack policy: {:?} preset", policy.preset());
                Some(single_game(
                    &app,
                    apk.mounted(&registry),
                    None,
                    key_file.as_deref(),
                    policy,
                ))
            }
            Boot::Legacy(dir) => {
                log::info!("Game data: {}", dir.display());
                Some(single_game(
                    &app,
                    wolf_host::open_dir_files_with(&dir, &registry),
                    Some(&dir),
                    key_file.as_deref(),
                    SettingsPolicy::unpackaged(TargetPlatform::Android),
                ))
            }
            Boot::Launcher => None,
        };
        let mut mobile = match single {
            Some(Ok(mobile)) => mobile,
            Some(Err(refusal)) => {
                // The launcher tells the player why when the game is chosen.
                log::error!("{refusal}");
                launcher(location, legacy)
            }
            None => launcher(location, legacy),
        };
        if let Some(picker) = picker {
            mobile.set_picker(picker);
        }
        configure_mobile(&mut mobile, &app, external.as_deref(), internal.as_deref());
        let (locale, spoken) = (app.clone(), platform.clone());
        mobile.set_locale(move || spoken.follow_locale(locale.config().language().as_deref()));
        let event_loop = EventLoop::builder().with_android_app(app).build()?;
        event_loop.run_app(&mut mobile)?;
        Ok(())
    }

    /// What the games started here take from the device: the `SoundFont` to play, the time zone
    /// and the language.
    fn android_platform(
        app: &AndroidApp,
        picker: Option<&JniPicker>,
        external: Option<&Path>,
        internal: Option<&Path>,
    ) -> Rc<AndroidPlatform> {
        // The engine's own SoundFont is an asset of the APK; the player's choice is a copy in the
        // app's files folder, named in the settings.
        let soundfonts = SoundFontPlan::from_environment(
            settings_file(internal),
            soundfonts_dir(external, internal),
            Some(AppAsset::new(std::sync::Arc::new(app.asset_manager()))),
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
            });
        let utc_offset = picker.map_or(0, |picker| picker.utc_offset_seconds(now));
        Rc::new(AndroidPlatform {
            utc_offset,
            ..AndroidPlatform::new(soundfonts).with_locale(app.config().language().as_deref())
        })
    }

    /// Makes the folder an added game is copied to, so that it can be found from a file
    /// manager. A failure is logged, never fatal.
    fn create_games_dir(app_folders: &AppFolders) {
        if let Some(dir) = app_folders.game_dirs().first()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            log::warn!("cannot create {}: {e}", dir.display());
        }
    }

    /// The system file picker; `None`, with the reason logged, when it is not available.
    fn open_picker(app: &AndroidApp) -> Option<std::sync::Arc<JniPicker>> {
        match JniPicker::new(app) {
            Ok(picker) => Some(std::sync::Arc::new(picker)),
            Err(e) => {
                log::error!("the file picker is not available: {e}");
                None
            }
        }
    }

    /// The creator's key, looked up in the app's own files folder (which needs no
    /// permission), and the extra archive parameters the player left beside it (absent or
    /// invalid, start-up goes on), into `registry`. Returns the key file's path.
    fn load_keys(
        registry: &ContainerRegistry,
        external: Option<&Path>,
        internal: Option<&Path>,
    ) -> Option<PathBuf> {
        let key_file = game_passphrase_file(external, internal);
        if let Some(key) = key_file.as_deref().and_then(read_game_passphrase) {
            registry.set_game_passphrase(Some(key));
        }
        if let Some(config) = keys_file(external, internal)
            .as_deref()
            .and_then(read_archive_keys)
        {
            registry.merge_archive_keys(config);
        }
        key_file
    }

    /// The app around the player: the player's settings (kept for the library and for a
    /// packaged game alike; the library's settings screen, the storage question and the
    /// update check belong to the library alone), the system bars, the haptics, the synthetic
    /// voice, the device's own face (Roboto) for the overlay and the library screen, and the
    /// early font scan.
    fn configure_mobile(
        mobile: &mut MobileApp,
        app: &AndroidApp,
        external: Option<&Path>,
        internal: Option<&Path>,
    ) {
        if let (Some(file), Some(folder)) =
            (settings_file(internal), soundfonts_dir(external, internal))
        {
            mobile.set_settings(file, folder);
            if mobile.is_launcher() {
                // The storage build asks once whether the games may live in the shared folder.
                mobile.offer_shared_folder();
                // A look at GitHub for a newer release, in the background and at most once a
                // day unless the player turned it off; the About section of the settings says
                // what it found.
                mobile.auto_check_for_updates();
            }
        }
        let bars = app.clone();
        mobile.set_system_ui(move || crate::system_ui::apply(&bars));
        let cutout = app.clone();
        mobile.set_safe_top(move || crate::system_ui::safe_inset_top(&cutout));
        let screen = app.clone();
        mobile.set_keep_screen_on(move |on| crate::system_ui::set_keep_screen_on(&screen, on));
        let buzzer = app.clone();
        mobile.set_haptics({
            let buzzer = buzzer.clone();
            move || crate::haptics::tick(&buzzer)
        });
        mobile.set_ui_haptics(move |cue| crate::haptics::play(&buzzer, cue));
        mobile.set_ui_audio(crate::audio::UiAudio::on_device());
        match JniSpeech::new(app) {
            Ok(speech) => mobile.set_speech_engine(Rc::new(AndroidSpeech(speech))),
            Err(e) => log::warn!("No synthetic voice, spoken text stays unspoken: {e}"),
        }
        mobile.set_ui_font(wolf_host::FontLibrary::system_ui_font());
        match JniPicker::new(app) {
            Ok(activity) => mobile.set_activity_ending(move || activity.activity_ending()),
            // The process is then ended by the Java side's limit, unsaved.
            Err(e) => log::warn!("The app will not hear that its activity ends: {e}"),
        }
        if mobile.is_launcher() {
            // Indexing the device's fonts takes seconds on a phone: it runs while the library is
            // on screen, and a game started at once finds it done or joins it
            // ([`wolf_host::warm_system_fonts`]).
            if let Err(e) = std::thread::Builder::new()
                .name("font-scan".to_owned())
                .spawn(wolf_host::warm_system_fonts)
            {
                log::warn!("the font scan could not start early: {e}");
            }
        }
    }
}

/// Runs the Android player in `app`, reading the container formats of
/// `registry`: the launcher, or the app's one game.
///
/// # Errors
///
/// The event loop cannot be built or fails.
#[cfg(target_os = "android")]
pub fn run(
    app: winit::platform::android::activity::AndroidApp,
    registry: wolf_host::ContainerRegistry,
) -> Result<(), Box<dyn std::error::Error>> {
    entry::run(app, registry)
}

/// The `NativeActivity`'s entry point, looked up by name by the activity glue.
#[cfg(all(target_os = "android", feature = "entry"))]
#[allow(unsafe_code)] // `no_mangle` is the glue's only way to find this function.
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    let config = logger::LogConfig::discover();
    let mut logcat = android_logger::Config::default()
        .with_max_level(config.max_level)
        .with_tag(logger::TAG)
        .format(|f, record| write!(f, "[{}] {}", record.target(), record.args()));
    if let Some(directives) = &config.directives {
        logcat = logcat.with_filter(
            android_logger::FilterBuilder::new()
                .parse(directives)
                .build(),
        );
    }
    // The session log sits in front of logcat: warnings and errors are kept for "Export Logs"
    // whatever the filter says.
    diagnostics::set_files_dir(app.internal_data_path());
    // The default hook writes to stderr, which an Android app never shows.
    std::panic::set_hook(Box::new(|info| {
        log::error!("CRASH: Panic in EasyWolf: {info}");
        let backtrace = std::backtrace::Backtrace::capture();
        log::error!("CRASH: Backtrace:\n{backtrace}");
    }));
    // This hook runs first, writes crash.log, then hands over to the logcat one above.
    diagnostics::install(
        Some(Box::new(android_logger::AndroidLogger::new(logcat))),
        config.max_level,
    );
    // This is the thread that runs the game and draws it.
    cpu_floor::apply();
    if let Err(e) = run(app, wolf_plugin::container_registry()) {
        log::error!("EasyWolf stopped: {e}");
    }
    // One event loop can be built per process, so a later activity could not run here, and the
    // main thread may be waiting in `onDestroy` for this one: end the process, so that the next
    // start is a fresh one.
    log::logger().flush();
    std::process::exit(0);
}
