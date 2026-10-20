// crates/wolf-android/src/lib.rs
//! `EasyWolf` Android front end: [`wolf_host::EngineHost`] in a
//! `NativeActivity`, drawn into the activity's window through softbuffer and
//! played with an on-screen gamepad.
//!
//! The `NativeActivity` loads `libmain.so` and calls [`android_main`]. Off
//! Android the crate builds as a plain library so its input, scaling and
//! lifecycle logic run under `cargo test`.

pub mod app;
pub mod audio;
pub mod files;
pub mod hud;
pub mod input;
pub mod midi;
pub mod scaler;
pub mod text_entry;
pub mod timestep;

#[cfg(target_os = "android")]
mod entry {
    use std::error::Error;
    use std::path::Path;
    use std::rc::Rc;

    use winit::event_loop::EventLoop;
    use winit::platform::android::EventLoopBuilderExtAndroid;
    use winit::platform::android::activity::AndroidApp;
    use wolf_host::{AssetLoader, EngineHost, GameFiles};

    use crate::app::MobileApp;
    use crate::audio::AndroidAudio;
    use crate::files::{ApkFiles, DirFiles, GameFolder, find_sideloaded_data, font_files_in};

    /// The game's files: a sideloaded `Data` folder, else the APK's assets;
    /// `None` runs the synthetic game. The sideloaded folder is also returned
    /// so the fonts around it can be loaded.
    fn find_game(app: &AndroidApp) -> (Option<Rc<dyn GameFiles>>, Option<std::path::PathBuf>) {
        let external = app.external_data_path();
        if let Some(dir) = find_sideloaded_data(external.as_deref()) {
            log::info!("Game data: {}", dir.display());
            return (Some(Rc::new(DirFiles::new(&dir))), Some(dir));
        }
        if let Some(files) = ApkFiles::open(app.asset_manager()) {
            log::info!("Game data: APK assets");
            return (Some(Rc::new(files)), None);
        }
        log::warn!("No game data found; running the synthetic game");
        (None, None)
    }

    pub fn run(app: AndroidApp) -> Result<(), Box<dyn Error>> {
        let (files, data_dir) = find_game(&app);
        let audio = AndroidAudio::new(files.clone(), data_dir.as_deref());
        let audio_control = audio.control();
        let loaded = AssetLoader::load_from(files);
        let fps = loaded.fps;
        let mut host = EngineHost::new(loaded);
        host.set_audio(Box::new(audio));
        // Saves live in the app's private storage, whatever the game's source.
        if let Some(dir) = app.internal_data_path() {
            host.set_game_folder(Rc::new(GameFolder::new(dir)));
        }
        if let Some(game_dir) = data_dir.as_deref().and_then(Path::parent) {
            host.add_game_fonts(font_files_in(game_dir));
        }
        host.use_system_fonts();
        // A new run rolls new numbers; tests keep the default seed.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        #[allow(clippy::cast_possible_truncation)]
        let seed = seed as u64;
        host.events.world.random = wolf_core::SeededRandom::new(seed);

        let mut mobile = MobileApp::new(host, fps);
        mobile.set_audio_control(audio_control);
        let event_loop = EventLoop::builder().with_android_app(app).build()?;
        event_loop.run_app(&mut mobile)?;
        Ok(())
    }
}

/// The NativeActivity's entry point, looked up by name by the activity glue.
#[cfg(target_os = "android")]
#[allow(unsafe_code)] // `no_mangle` is the glue's only way to find this function.
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("EasyWolf"),
    );
    if let Err(e) = entry::run(app) {
        log::error!("EasyWolf stopped: {e}");
    }
}
