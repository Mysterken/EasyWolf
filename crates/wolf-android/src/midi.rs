//! MIDI background music: Standard MIDI Files synthesized through a
//! SoundFont with `rustysynth` and streamed as a `rodio` source.
//!
//! Synthesis runs on a thread of its own, a ring of blocks ahead of rodio's mixer
//! (`crate::block_ring`), never on the simulation thread nor in the audio callback. The SoundFont (tens of MB)
//! is parsed once, on a background thread, when the first MIDI track starts;
//! until it is ready that track plays silence, then starts from its
//! beginning.
//!
//! Which SoundFont plays is decided once per game, when it starts ([`SoundFontPlan::find`]): the
//! file the player chose in Settings, else `EASYWOLF_SOUNDFONT` (development), else one the game
//! carries, else the app's own (microGM, an asset of the APK).

use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use wolf_host::native_audio::{SoundFontCandidate, SoundFontInput, SoundFontLoader};
use wolf_host::{GameFiles, Settings, SoundFontChoice};

use crate::files::AssetSource;

pub use wolf_host::native_audio::SOUNDFONT_ENV;

/// The SoundFont's file name beside a game, in the game's files and in the
/// APK.
const SOUNDFONT_FILE: &str = "soundfont.sf2";
/// The SoundFont the app carries, as an asset of the APK.
const APP_SOUNDFONT: &CStr = c"soundfont.sf2";
/// Where the APK may carry the SoundFont, through [`GameFiles`].
const BUNDLED_SOUNDFONTS: [&str; 2] = ["soundfont.sf2", "Data/soundfont.sf2"];

/// Where a SoundFont is read from.
#[derive(Debug, Clone)]
pub enum SoundFontSource {
    /// A file on the device's storage.
    File(PathBuf),
    /// A file of the game's own files (the APK's assets).
    Bundled(Rc<dyn GameFiles>, &'static str),
    /// The app's own SoundFont, an asset of the APK read through the NDK's asset manager.
    App(AppAsset),
}

/// The SoundFont the app carries in its APK's assets. It is read where the SoundFont is loaded,
/// on the loader's thread, so the asset manager behind it is shared between threads.
#[derive(Clone)]
pub struct AppAsset {
    assets: Arc<dyn AssetSource + Send + Sync>,
}

impl AppAsset {
    /// Creates the source reading from the app's bundled `assets`.
    pub fn new(assets: Arc<dyn AssetSource + Send + Sync>) -> Self {
        Self { assets }
    }

    /// Whether the APK lists the asset; the folder is listed, not the file read.
    fn exists(&self) -> bool {
        self.assets
            .list_assets(c"")
            .iter()
            .any(|name| name.as_bytes() == APP_SOUNDFONT.to_bytes())
    }

    fn read(&self) -> Option<Vec<u8>> {
        self.assets.read_asset(APP_SOUNDFONT)
    }
}

impl std::fmt::Debug for AppAsset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppAsset").finish_non_exhaustive()
    }
}

impl PartialEq for AppAsset {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.assets, &other.assets)
    }
}

impl PartialEq for SoundFontSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (Self::Bundled(files, a), Self::Bundled(other_files, b)) => {
                Rc::ptr_eq(files, other_files) && a == b
            }
            (Self::App(a), Self::App(b)) => a == b,
            _ => false,
        }
    }
}

impl SoundFontSource {
    /// A name for log messages.
    pub fn describe(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Bundled(_, name) => format!("APK asset {name}"),
            Self::App(_) => format!("the app's APK asset {}", SOUNDFONT_FILE),
        }
    }
}

/// Where the app looks for the SoundFont of a game's MIDI music, beyond the game's own files.
#[derive(Debug, Clone, Default)]
pub struct SoundFontPlan {
    /// The settings file, read each time a game starts: it holds the player's choice.
    pub settings_file: Option<PathBuf>,
    /// The folder the player's chosen SoundFont is copied into.
    pub soundfonts_dir: Option<PathBuf>,
    /// `EASYWOLF_SOUNDFONT`, a development override.
    pub env: Option<PathBuf>,
    /// The app's own SoundFont.
    pub app_asset: Option<AppAsset>,
    /// Folders searched after the game's own files and before the app's own SoundFont
    /// ([`crate::location::LibraryLocation::soundfont_dirs`]), in order.
    pub extra_dirs: Vec<PathBuf>,
}

impl SoundFontPlan {
    /// A plan with the override the process environment names, if any.
    pub fn from_environment(
        settings_file: Option<PathBuf>,
        soundfonts_dir: Option<PathBuf>,
        app_asset: Option<AppAsset>,
    ) -> Self {
        let env = std::env::var_os(SOUNDFONT_ENV).map(PathBuf::from);
        if let Some(path) = env.as_deref().filter(|path| !path.is_file()) {
            log::warn!(
                "{SOUNDFONT_ENV}={} is not a file; searching elsewhere",
                path.display()
            );
        }
        Self {
            settings_file,
            soundfonts_dir,
            env,
            app_asset,
            extra_dirs: Vec::new(),
        }
    }

    /// The file the player chose, as the settings say now; `None` for the built-in choice and
    /// when the chosen copy has vanished.
    pub fn chosen(&self) -> Option<PathBuf> {
        let settings = Settings::load(self.settings_file.as_deref()?);
        let path = chosen_soundfont_path(&settings, self.soundfonts_dir.as_deref()?)?;
        path.is_file().then_some(path)
    }

    /// The SoundFont to use: the player's choice, else `EASYWOLF_SOUNDFONT`, else one in the
    /// game's folder or its `Data` folder (`data_dir` is the sideloaded `Data` folder, so its
    /// parent is the game's folder) or among the game's own `files`, else one in the
    /// [`extra_dirs`](Self::extra_dirs), else the app's.
    pub fn find(
        &self,
        files: Option<&Rc<dyn GameFiles>>,
        data_dir: Option<&Path>,
    ) -> Option<SoundFontSource> {
        first_soundfont(
            self.chosen(),
            self.env.clone(),
            files,
            data_dir,
            &self.extra_dirs,
            self.app_asset.as_ref(),
        )
    }
}

/// Where the copy of the SoundFont `settings` choose is, below `soundfonts_dir`; `None` for the
/// built-in one. The name was checked when the settings were read.
pub fn chosen_soundfont_path(settings: &Settings, soundfonts_dir: &Path) -> Option<PathBuf> {
    match &settings.soundfont {
        SoundFontChoice::Builtin => None,
        SoundFontChoice::File(name) => Some(soundfonts_dir.join(name)),
    }
}

/// [`SoundFontPlan::find`] with explicit inputs, in the order of its search. A path that is no
/// file is looked past.
fn first_soundfont(
    chosen: Option<PathBuf>,
    env: Option<PathBuf>,
    files: Option<&Rc<dyn GameFiles>>,
    data_dir: Option<&Path>,
    extra_dirs: &[PathBuf],
    app: Option<&AppAsset>,
) -> Option<SoundFontSource> {
    let game_dir = data_dir.and_then(Path::parent);
    chosen
        .into_iter()
        .chain(env)
        .chain(game_dir.and_then(soundfont_in))
        .chain(data_dir.and_then(soundfont_in))
        .find(|path| path.is_file())
        .map(SoundFontSource::File)
        .or_else(|| bundled_soundfont(files?))
        .or_else(|| {
            extra_dirs
                .iter()
                .find_map(|dir| soundfont_in(dir))
                .map(SoundFontSource::File)
        })
        .or_else(|| {
            app.filter(|app| app.exists())
                .cloned()
                .map(SoundFontSource::App)
        })
}

/// The SoundFont lying in `dir`: `soundfont.sf2`, else the first `.sf2` file by name. A game may
/// name its own anything, and an import keeps it as it is.
fn soundfont_in(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("sf2"))
        })
        .collect();
    found.sort();
    let named = |path: &PathBuf| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(SOUNDFONT_FILE))
    };
    let at = found.iter().position(named).unwrap_or(0);
    (!found.is_empty()).then(|| found.swap_remove(at))
}

/// The SoundFont the game's own files carry. Listing the folder finds it
/// without reading it.
fn bundled_soundfont(files: &Rc<dyn GameFiles>) -> Option<SoundFontSource> {
    BUNDLED_SOUNDFONTS.into_iter().find_map(|name| {
        let dir = name.rsplit_once('/').map_or("", |(dir, _)| dir);
        files
            .list(dir)
            .iter()
            .any(|entry| entry == name)
            .then(|| SoundFontSource::Bundled(Rc::clone(files), name))
    })
}

/// The loader of the SoundFont at `source`: the file is read on the loader's thread (the game's
/// files, which are not `Send`, are read here, where the first `slot()` call is made).
pub fn soundfont_loader(source: &SoundFontSource) -> SoundFontLoader {
    let source = source.clone();
    SoundFontLoader::new(move || {
        let input = match &source {
            SoundFontSource::File(path) => SoundFontInput::File(path.clone()),
            SoundFontSource::Bundled(files, name) => match files.read(name) {
                Some(bytes) => SoundFontInput::Bytes(bytes),
                None => SoundFontInput::Read(Box::new(|| None)),
            },
            SoundFontSource::App(asset) => {
                let asset = asset.clone();
                SoundFontInput::Read(Box::new(move || asset.read()))
            }
        };
        vec![SoundFontCandidate::new(source.describe(), input)]
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::ffi::CString;
    use wolf_host::MemoryFiles;
    use wolf_host::native_audio::MidiSource;
    use wolf_host::native_audio::test_support::{one_note_midi, system_soundfont, wait_for};

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easywolf-android-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bundled(paths: &[&str]) -> Rc<dyn GameFiles> {
        let mut files = MemoryFiles::new();
        for path in paths {
            files.insert(path, b"sf2".to_vec());
        }
        Rc::new(files)
    }

    /// The assets of an APK, as the NDK serves them: the root folder lists the names in it.
    pub(crate) struct FakeAssets(pub(crate) Vec<(&'static str, Vec<u8>)>);

    impl AssetSource for FakeAssets {
        fn read_asset(&self, name: &CStr) -> Option<Vec<u8>> {
            let name = name.to_str().ok()?;
            self.0
                .iter()
                .find(|(asset, _)| *asset == name)
                .map(|(_, bytes)| bytes.clone())
        }

        fn open_source(&self, name: &CStr) -> Option<Rc<dyn wolf_parsers::ByteSource>> {
            Some(Rc::new(self.read_asset(name)?))
        }

        fn list_assets(&self, dir: &CStr) -> Vec<CString> {
            if !dir.to_bytes().is_empty() {
                return Vec::new();
            }
            self.0
                .iter()
                .filter(|(asset, _)| !asset.contains('/'))
                .filter_map(|(asset, _)| CString::new(*asset).ok())
                .collect()
        }
    }

    pub(crate) fn app_asset(assets: Vec<(&'static str, Vec<u8>)>) -> AppAsset {
        AppAsset::new(Arc::new(FakeAssets(assets)))
    }

    /// The SoundFont the web client carries, which is checked in.
    pub(crate) fn micro_gm() -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../wolf-web/assets/soundfont.sf2"),
        )
        .unwrap()
    }

    /// The places a SoundFont may be, highest priority first.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Place {
        Chosen,
        Env,
        GameFolder,
        DataFolder,
        GameFiles,
        App,
    }

    const PLACES: [Place; 6] = [
        Place::Chosen,
        Place::Env,
        Place::GameFolder,
        Place::DataFolder,
        Place::GameFiles,
        Place::App,
    ];

    #[test]
    fn soundfont_search_order_holds_for_every_combination() {
        let root = temp_dir("sf2-order");
        let game = root.join("game");
        let data = game.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let apk = bundled(&["soundfont.sf2"]);
        let asset = app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
        let (chosen, env) = (root.join("chosen.sf2"), root.join("env.sf2"));
        let (in_game, in_data) = (game.join("soundfont.sf2"), data.join("soundfont.sf2"));

        for mask in 0..(1u32 << PLACES.len()) {
            let present = |place: Place| {
                let bit = PLACES.iter().position(|&p| p == place).unwrap();
                mask & (1 << bit) != 0
            };
            for file in [&chosen, &env, &in_game, &in_data] {
                let _ = std::fs::remove_file(file);
            }
            for (place, file) in [
                (Place::Chosen, &chosen),
                (Place::Env, &env),
                (Place::GameFolder, &in_game),
                (Place::DataFolder, &in_data),
            ] {
                if present(place) {
                    std::fs::write(file, b"").unwrap();
                }
            }
            // A name that is no file is looked past, whichever place it was given for.
            let found = first_soundfont(
                Some(chosen.clone()),
                Some(env.clone()),
                present(Place::GameFiles).then_some(&apk),
                Some(&data),
                &[],
                present(Place::App).then_some(&asset),
            );
            let expected = PLACES
                .iter()
                .find(|&&place| present(place))
                .map(|place| match place {
                    Place::Chosen => SoundFontSource::File(chosen.clone()),
                    Place::Env => SoundFontSource::File(env.clone()),
                    Place::GameFolder => SoundFontSource::File(in_game.clone()),
                    Place::DataFolder => SoundFontSource::File(in_data.clone()),
                    Place::GameFiles => SoundFontSource::Bundled(apk.clone(), "soundfont.sf2"),
                    Place::App => SoundFontSource::App(asset.clone()),
                });
            assert_eq!(found, expected, "mask {mask:06b}");
        }
        // Nothing asked for, nothing found: no stray lookup of a shared-storage folder.
        assert_eq!(first_soundfont(None, None, None, None, &[], None), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_game_may_name_its_soundfont_anything_and_soundfont_sf2_wins() {
        let root = temp_dir("sf2-names");
        let game = root.join("game");
        let data = game.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let find = || first_soundfont(None, None, None, Some(&data), &[], None);
        std::fs::write(game.join("readme.txt"), b"").unwrap();
        std::fs::create_dir(game.join("folder.sf2")).unwrap();
        assert_eq!(find(), None, "a text file and a folder are no SoundFont");
        std::fs::write(game.join("b.SF2"), b"").unwrap();
        std::fs::write(game.join("a.sf2"), b"").unwrap();
        assert_eq!(find(), Some(SoundFontSource::File(game.join("a.sf2"))));
        std::fs::write(game.join("SoundFont.sf2"), b"").unwrap();
        assert_eq!(
            find(),
            Some(SoundFontSource::File(game.join("SoundFont.sf2")))
        );
        // The game folder is searched before its Data folder.
        std::fs::write(data.join("soundfont.sf2"), b"").unwrap();
        assert_eq!(
            find(),
            Some(SoundFontSource::File(game.join("SoundFont.sf2")))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_extra_folders_come_after_the_games_own_files_and_before_the_apps() {
        let root = temp_dir("sf2-extra");
        let (first, second) = (root.join("first"), root.join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let extra = [first.clone(), second.clone()];
        let app = app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
        let apk = bundled(&["soundfont.sf2"]);
        // Nothing in them: the app's own.
        assert_eq!(
            first_soundfont(None, None, None, None, &extra, Some(&app)),
            Some(SoundFontSource::App(app.clone()))
        );
        // The later folder is used when the earlier one is empty, the earlier one when both hold one.
        std::fs::write(second.join("b.sf2"), b"").unwrap();
        assert_eq!(
            first_soundfont(None, None, None, None, &extra, Some(&app)),
            Some(SoundFontSource::File(second.join("b.sf2")))
        );
        std::fs::write(first.join("a.sf2"), b"").unwrap();
        assert_eq!(
            first_soundfont(None, None, None, None, &extra, Some(&app)),
            Some(SoundFontSource::File(first.join("a.sf2")))
        );
        // A SoundFont among the game's own files wins over them.
        assert_eq!(
            first_soundfont(None, None, Some(&apk), None, &extra, Some(&app)),
            Some(SoundFontSource::Bundled(apk.clone(), "soundfont.sf2"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_apk_may_keep_the_soundfont_in_its_data_folder() {
        let apk = bundled(&["Data/soundfont.sf2"]);
        assert_eq!(
            first_soundfont(None, None, Some(&apk), None, &[], None),
            Some(SoundFontSource::Bundled(apk.clone(), "Data/soundfont.sf2"))
        );
        let other = bundled(&["Data/other.sf2", "SE/soundfont.sf2"]);
        assert_eq!(
            first_soundfont(None, None, Some(&other), None, &[], None),
            None
        );
    }

    #[test]
    fn the_apps_asset_is_found_only_when_the_apk_lists_it() {
        let present = app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
        assert_eq!(
            first_soundfont(None, None, None, None, &[], Some(&present)),
            Some(SoundFontSource::App(present.clone()))
        );
        // The APK has no such asset: silence, not a source that fails later.
        let absent = app_asset(vec![("other.bin", b"x".to_vec())]);
        assert_eq!(
            first_soundfont(None, None, None, None, &[], Some(&absent)),
            None
        );
        assert_eq!(
            first_soundfont(None, None, None, None, &[], Some(&app_asset(Vec::new()))),
            None
        );
    }

    #[test]
    fn the_apps_asset_is_read_and_parsed_on_the_loader_thread() {
        let asset = app_asset(vec![("soundfont.sf2", micro_gm())]);
        let loader = soundfont_loader(&SoundFontSource::App(asset));
        assert!(!loader.failed());
        let slot = loader.slot();
        wait_for(&slot);
        assert!(!loader.failed());
        let soundfont = slot.get().unwrap().as_ref().unwrap();
        assert!(!soundfont.get_presets().is_empty(), "microGM has presets");
        assert!(Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
    }

    #[test]
    fn an_asset_that_cannot_be_read_ends_in_silence_and_not_a_crash() {
        // Listed, and then not readable (or not a SoundFont): the loader fails once.
        for bytes in [b"not a soundfont".to_vec(), Vec::new()] {
            let asset = app_asset(vec![("soundfont.sf2", bytes)]);
            let loader = soundfont_loader(&SoundFontSource::App(asset));
            let slot = loader.slot();
            wait_for(&slot);
            assert!(loader.failed());
            let midi = rustysynth::MidiFile::new_with_loop_type(
                &mut std::io::Cursor::new(one_note_midi()),
                rustysynth::MidiFileLoopType::RpgMaker,
            )
            .unwrap();
            let mut source = MidiSource::new(Arc::new(midi), slot, true);
            assert_eq!(source.next(), None);
        }
        let gone = AppAsset::new(Arc::new(FakeAssets(Vec::new())));
        let loader = soundfont_loader(&SoundFontSource::App(gone));
        wait_for(&loader.slot());
        assert!(loader.failed());
    }

    #[test]
    fn loader_reports_a_bundled_file_that_is_not_a_soundfont_as_failed() {
        let apk = bundled(&["soundfont.sf2"]);
        let loader = soundfont_loader(&SoundFontSource::Bundled(apk, "soundfont.sf2"));
        wait_for(&loader.slot());
        assert!(loader.failed());
    }

    #[test]
    fn loader_loads_a_bundled_soundfont() {
        let Some(path) = system_soundfont() else {
            return;
        };
        let mut files = MemoryFiles::new();
        files.insert("soundfont.sf2", std::fs::read(path).unwrap());
        let loader = soundfont_loader(&SoundFontSource::Bundled(Rc::new(files), "soundfont.sf2"));
        let slot = loader.slot();
        wait_for(&slot);
        assert!(!loader.failed());
        assert!(matches!(slot.get(), Some(Some(_))));
    }
}
