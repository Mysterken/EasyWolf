// crates/wolf-android/src/midi.rs
//! MIDI background music: Standard MIDI Files synthesized through a
//! SoundFont with `rustysynth` and streamed as a `rodio` source.
//!
//! Synthesis runs on a thread of its own, a ring of blocks ahead of rodio's mixer
//! ([`crate::block_ring`]), never on the simulation thread nor in the audio callback. The SoundFont (tens of MB)
//! is parsed once, on a background thread, when the first MIDI track starts;
//! until it is ready that track plays silence, then starts from its
//! beginning.
//!
//! Which SoundFont plays is decided once per game, when it starts ([`SoundFontPlan::find`]): the
//! file the player chose in Settings, else `EASYWOLF_SOUNDFONT` (development), else one the game
//! carries, else the app's own (microGM, an asset of the APK).

use std::cell::OnceCell;
use std::ffi::CStr;
use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rodio::Source;
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};
use wolf_host::{GameFiles, Settings, SoundFontChoice};

use crate::block_ring::{BlockProducer, BlockRing, Starved};
use crate::files::AssetSource;

/// Output rate of the synthesizer, in Hz.
pub const MIDI_SAMPLE_RATE: u32 = SYNTH_SAMPLE_RATE as u32;
/// The synthesizer renders stereo.
pub const MIDI_CHANNELS: u16 = 2;
/// Environment variable naming the SoundFont to use, ahead of every other
/// location.
pub const SOUNDFONT_ENV: &str = "EASYWOLF_SOUNDFONT";
/// The SoundFont's file name beside a game, in the game's files and in the
/// APK.
const SOUNDFONT_FILE: &str = "soundfont.sf2";
/// The SoundFont the app carries, as an asset of the APK.
const APP_SOUNDFONT: &CStr = c"soundfont.sf2";
/// Where the APK may carry the SoundFont, through [`GameFiles`].
const BUNDLED_SOUNDFONTS: [&str; 2] = ["soundfont.sf2", "Data/soundfont.sf2"];

const SYNTH_SAMPLE_RATE: i32 = 44_100;
/// Frames rendered per block (about 12 ms).
const BLOCK_FRAMES: usize = 512;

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

/// A SoundFont shared by every MIDI track: empty while it loads, then
/// `Some(soundfont)`, or `None` when it could not be loaded.
pub type SoundFontSlot = Arc<OnceLock<Option<Arc<SoundFont>>>>;

/// Loads a SoundFont once, on a background thread, on first use.
pub struct SoundFontLoader {
    source: SoundFontSource,
    slot: OnceCell<SoundFontSlot>,
}

impl SoundFontLoader {
    pub fn new(source: SoundFontSource) -> Self {
        Self {
            source,
            slot: OnceCell::new(),
        }
    }

    pub fn source(&self) -> &SoundFontSource {
        &self.source
    }

    /// The shared slot; the first call starts loading.
    pub fn slot(&self) -> SoundFontSlot {
        Arc::clone(self.slot.get_or_init(|| {
            let slot = SoundFontSlot::default();
            let description = self.source.describe();
            // The game's files are not `Send`: their bytes are read here,
            // the parsing is what takes the time.
            let input = match &self.source {
                SoundFontSource::File(path) => Ok(Input::File(path.clone())),
                SoundFontSource::Bundled(files, name) => files
                    .read(name)
                    .map(Input::Bytes)
                    .ok_or_else(|| "cannot read the asset".to_owned()),
                SoundFontSource::App(asset) => Ok(Input::Asset(asset.clone())),
            };
            // Whoever runs first (the thread, else this call) takes the input.
            let input = Arc::new(Mutex::new(Some(input)));
            let load = {
                let (target, input) = (Arc::clone(&slot), Arc::clone(&input));
                move || {
                    let input = input.lock().ok().and_then(|mut input| input.take());
                    if let Some(input) = input {
                        fill_slot(&target, &description, input);
                    }
                }
            };
            if let Err(error) = std::thread::Builder::new()
                .name("soundfont-loader".to_owned())
                .spawn(load.clone())
            {
                // No thread: load here, accepting the one-time hitch.
                log::warn!("no thread for the SoundFont loader ({error})");
                load();
            }
            slot
        }))
    }

    /// Whether loading finished and failed.
    pub fn failed(&self) -> bool {
        self.slot
            .get()
            .is_some_and(|slot| matches!(slot.get(), Some(None)))
    }
}

/// What the loading thread parses.
enum Input {
    File(PathBuf),
    Bytes(Vec<u8>),
    /// The app's asset, read here on the loader's thread.
    Asset(AppAsset),
}

fn fill_slot(
    slot: &OnceLock<Option<Arc<SoundFont>>>,
    description: &str,
    input: Result<Input, String>,
) {
    let soundfont = input
        .and_then(|input| match input {
            Input::File(path) => load_soundfont(&mut BufReader::new(
                File::open(path).map_err(|e| e.to_string())?,
            )),
            Input::Bytes(bytes) => load_soundfont(&mut Cursor::new(bytes)),
            Input::Asset(asset) => {
                let bytes = asset.read().ok_or("cannot read the asset")?;
                load_soundfont(&mut Cursor::new(bytes))
            }
        })
        .map_err(|error| {
            log::warn!("cannot load SoundFont {description}: {error}; MIDI music is skipped");
        })
        .ok();
    let _ = slot.set(soundfont.map(Arc::new));
}

/// Parses the SoundFont in `reader`.
pub fn load_soundfont(reader: &mut impl Read) -> Result<SoundFont, String> {
    SoundFont::new(reader).map_err(|error| error.to_string())
}

/// Blocks the ring holds ahead of the audio callback: 3 blocks of 512 frames, about 35 ms of music
/// at 44.1 kHz (8 held it 93 ms behind the game, on top of the stream's own delay).
const RING_BLOCKS: usize = 3;

/// Renders a MIDI file through a SoundFont, one block at a time, on the ring's thread: the
/// synthesizer is built there too, so neither it nor a block costs the audio callback anything.
struct SynthBlocks {
    midi: Arc<MidiFile>,
    soundfont: Arc<SoundFont>,
    looping: bool,
    sequencer: Option<MidiFileSequencer>,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl BlockProducer for SynthBlocks {
    fn render(&mut self, block: &mut Vec<f32>) -> bool {
        if self.sequencer.is_none() {
            let settings = SynthesizerSettings::new(SYNTH_SAMPLE_RATE);
            match Synthesizer::new(&self.soundfont, &settings) {
                Ok(synthesizer) => {
                    let mut sequencer = MidiFileSequencer::new(synthesizer);
                    sequencer.play(&self.midi, self.looping);
                    self.sequencer = Some(sequencer);
                }
                Err(error) => {
                    log::warn!("MIDI synthesizer: {error}");
                    return false;
                }
            }
        }
        let Some(sequencer) = self.sequencer.as_mut() else {
            return false;
        };
        if !self.looping && sequencer.end_of_sequence() {
            return false;
        }
        sequencer.render(&mut self.left, &mut self.right);
        block.clear();
        block.extend(
            self.left
                .iter()
                .zip(&self.right)
                .flat_map(|(left, right)| [*left, *right]),
        );
        true
    }
}

/// A MIDI file rendered as interleaved stereo `f32` samples at
/// [`MIDI_SAMPLE_RATE`]. Silent while the SoundFont loads; ends at once
/// when it failed to load, and at the end of the track unless looping.
///
/// The blocks are rendered ahead by a thread of their own ([`BlockRing`]), so the audio callback,
/// however small, only copies samples out.
pub struct MidiSource {
    midi: Arc<MidiFile>,
    soundfont: SoundFontSlot,
    looping: bool,
    starved: Starved,
    ring: Option<BlockRing>,
    finished: bool,
}

impl MidiSource {
    /// Plays `midi` with the SoundFont in `soundfont`; `looping` restarts it
    /// at its loop start (CC #111, else the beginning) after the end. A block that is late
    /// plays as silence: the audio callback never waits.
    pub fn new(midi: Arc<MidiFile>, soundfont: SoundFontSlot, looping: bool) -> Self {
        Self::with_starvation(midi, soundfont, looping, Starved::Silence)
    }

    /// Like [`Self::new`], for reading faster than real time: a late block is waited for.
    #[cfg(test)]
    pub fn offline(midi: Arc<MidiFile>, soundfont: SoundFontSlot, looping: bool) -> Self {
        Self::with_starvation(midi, soundfont, looping, Starved::Wait)
    }

    fn with_starvation(
        midi: Arc<MidiFile>,
        soundfont: SoundFontSlot,
        looping: bool,
        starved: Starved,
    ) -> Self {
        Self {
            midi,
            soundfont,
            looping,
            starved,
            ring: None,
            finished: false,
        }
    }

    /// Starts rendering once the SoundFont is there. `false` when the source ended instead;
    /// until the SoundFont is loaded the ring stays unset and the source plays silence.
    fn start_ring(&mut self) -> bool {
        let soundfont = match self.soundfont.get() {
            None => return true,
            Some(None) => {
                self.finished = true;
                return false;
            }
            Some(Some(soundfont)) => Arc::clone(soundfont),
        };
        let producer = SynthBlocks {
            midi: Arc::clone(&self.midi),
            soundfont,
            looping: self.looping,
            sequencer: None,
            left: vec![0.0; BLOCK_FRAMES],
            right: vec![0.0; BLOCK_FRAMES],
        };
        match BlockRing::spawn(producer, RING_BLOCKS, self.starved) {
            Ok(ring) => self.ring = Some(ring),
            Err(error) => {
                log::warn!("MIDI render thread: {error}");
                self.finished = true;
                return false;
            }
        }
        true
    }
}

impl Iterator for MidiSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.finished {
            return None;
        }
        if self.ring.is_none() && !self.start_ring() {
            return None;
        }
        let Some(ring) = self.ring.as_mut() else {
            return Some(0.0);
        };
        let sample = ring.next_sample();
        self.finished = sample.is_none();
        sample
    }
}

impl Source for MidiSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        MIDI_CHANNELS
    }

    fn sample_rate(&self) -> u32 {
        MIDI_SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rustysynth::MidiFileLoopType;
    use std::ffi::CString;
    use wolf_host::MemoryFiles;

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
        let loader = SoundFontLoader::new(SoundFontSource::App(asset));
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
            let loader = SoundFontLoader::new(SoundFontSource::App(asset));
            let slot = loader.slot();
            wait_for(&slot);
            assert!(loader.failed());
            let mut source = MidiSource::new(parse(&one_note_midi()), slot, true);
            assert_eq!(source.next(), None);
        }
        let gone = AppAsset::new(Arc::new(FakeAssets(Vec::new())));
        let loader = SoundFontLoader::new(SoundFontSource::App(gone));
        wait_for(&loader.slot());
        assert!(loader.failed());
    }

    fn wait_for(slot: &SoundFontSlot) {
        while slot.get().is_none() {
            std::thread::yield_now();
        }
    }

    #[test]
    fn loader_reports_a_missing_file_as_failed() {
        let loader = SoundFontLoader::new(SoundFontSource::File(PathBuf::from(
            "/nonexistent/easywolf.sf2",
        )));
        assert!(!loader.failed());
        let slot = loader.slot();
        wait_for(&slot);
        assert!(loader.failed());
        assert!(Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
    }

    #[test]
    fn loader_reports_a_bundled_file_that_is_not_a_soundfont_as_failed() {
        let apk = bundled(&["soundfont.sf2"]);
        let loader = SoundFontLoader::new(SoundFontSource::Bundled(apk, "soundfont.sf2"));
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
        let loader =
            SoundFontLoader::new(SoundFontSource::Bundled(Rc::new(files), "soundfont.sf2"));
        let slot = loader.slot();
        wait_for(&slot);
        assert!(!loader.failed());
        assert!(matches!(slot.get(), Some(Some(_))));
    }

    /// A General MIDI SoundFont of the development host, if it has one.
    fn system_soundfont() -> Option<PathBuf> {
        let found = [
            "/usr/share/sounds/sf2/FluidR3_GM.sf2",
            "/usr/share/sounds/sf2/default-GM.sf2",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file());
        if found.is_none() {
            eprintln!("skipped: no SoundFont found");
        }
        found
    }

    /// A format 0 Standard MIDI File: middle C on piano for one beat at
    /// 120 BPM (0.5 s), then the end of the track.
    pub(crate) fn one_note_midi() -> Vec<u8> {
        let track: &[u8] = &[
            0x00, 0x90, 60, 100, // note on
            0x83, 0x60, 0x80, 60, 0, // 480 ticks later, note off
            0x00, 0xFF, 0x2F, 0x00, // end of track
        ];
        let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk".to_vec();
        smf.extend_from_slice(&u32::try_from(track.len()).unwrap().to_be_bytes());
        smf.extend_from_slice(track);
        smf
    }

    fn parse(bytes: &[u8]) -> Arc<MidiFile> {
        let midi =
            MidiFile::new_with_loop_type(&mut Cursor::new(bytes), MidiFileLoopType::RpgMaker)
                .unwrap();
        Arc::new(midi)
    }

    fn loaded_slot() -> Option<SoundFontSlot> {
        let file = File::open(system_soundfont()?).ok()?;
        let soundfont = load_soundfont(&mut BufReader::new(file)).ok()?;
        Some(Arc::new(OnceLock::from(Some(Arc::new(soundfont)))))
    }

    fn peak(samples: impl Iterator<Item = f32>) -> f32 {
        samples.fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn reports_stereo_at_44_1_khz_and_plays_silence_while_loading() {
        let source = MidiSource::new(parse(&one_note_midi()), SoundFontSlot::default(), false);
        assert_eq!(source.channels(), 2);
        assert_eq!(source.sample_rate(), 44_100);
        assert_eq!(source.total_duration(), None);
        let samples: Vec<f32> = source.take(44_100 * 2 * 2).collect();
        assert_eq!(samples.len(), 44_100 * 2 * 2);
        assert_eq!(peak(samples.into_iter()), 0.0);
    }

    #[test]
    fn a_failed_soundfont_ends_the_source() {
        let mut source = MidiSource::new(
            parse(&one_note_midi()),
            Arc::new(OnceLock::from(None)),
            true,
        );
        assert_eq!(source.next(), None);
        assert_eq!(source.next(), None);
    }

    #[test]
    fn one_note_renders_audible_samples_then_ends() {
        let Some(slot) = loaded_slot() else {
            return;
        };
        let samples: Vec<f32> = MidiSource::offline(parse(&one_note_midi()), slot, false).collect();
        assert!(samples.len() >= 44_100, "{} samples", samples.len());
        assert!(samples.len() < 44_100 * 2, "{} samples", samples.len());
        assert!(peak(samples.into_iter()) > 0.01);
    }

    #[test]
    fn the_end_of_a_file_is_exactly_the_blocks_the_sequencer_renders() {
        let Some(slot) = loaded_slot() else {
            return;
        };
        let midi = parse(&one_note_midi());
        // What the producer renders: whole blocks until the sequencer says it is over.
        let soundfont = slot.get().unwrap().clone().unwrap();
        let settings = SynthesizerSettings::new(SYNTH_SAMPLE_RATE);
        let mut sequencer =
            MidiFileSequencer::new(Synthesizer::new(&soundfont, &settings).unwrap());
        sequencer.play(&midi, false);
        let (mut left, mut right) = (vec![0.0; BLOCK_FRAMES], vec![0.0; BLOCK_FRAMES]);
        let mut expected = Vec::new();
        while !sequencer.end_of_sequence() {
            sequencer.render(&mut left, &mut right);
            expected.extend(left.iter().zip(&right).flat_map(|(l, r)| [*l, *r]));
        }
        let mut source = MidiSource::offline(midi, slot, false);
        let played: Vec<f32> = source.by_ref().collect();
        // No silence is appended after the last block, and the source stays ended.
        assert_eq!(played.len(), expected.len());
        assert!(played == expected, "the samples differ");
        assert_eq!(source.next(), None);
        assert_eq!(source.ring.as_ref().map(BlockRing::underruns), Some(0));
    }

    /// The synthesizer's output for `midi`, rendered in blocks straight from the sequencer.
    fn rendered_directly(midi: &Arc<MidiFile>, slot: &SoundFontSlot, frames: usize) -> Vec<f32> {
        let soundfont = slot.get().unwrap().clone().unwrap();
        let settings = SynthesizerSettings::new(SYNTH_SAMPLE_RATE);
        let mut sequencer =
            MidiFileSequencer::new(Synthesizer::new(&soundfont, &settings).unwrap());
        sequencer.play(midi, true);
        let (mut left, mut right) = (vec![0.0; BLOCK_FRAMES], vec![0.0; BLOCK_FRAMES]);
        let mut out = Vec::new();
        while out.len() < frames * 2 {
            sequencer.render(&mut left, &mut right);
            out.extend(left.iter().zip(&right).flat_map(|(l, r)| [*l, *r]));
        }
        out.truncate(frames * 2);
        out
    }

    #[test]
    fn the_source_stays_continuous_for_callbacks_smaller_and_larger_than_a_block() {
        let Some(slot) = loaded_slot() else {
            return;
        };
        let midi = parse(&one_note_midi());
        let frames = BLOCK_FRAMES * 7 + 100;
        let expected = rendered_directly(&midi, &slot, frames);
        assert!(peak(expected.iter().copied()) > 0.01);
        // A callback of 96 or 240 frames (the device's bursts), one of exactly a block, and
        // larger ones that straddle several.
        for callback in [
            96,
            240,
            BLOCK_FRAMES - 1,
            BLOCK_FRAMES,
            1000,
            BLOCK_FRAMES * 3,
        ] {
            let mut source = MidiSource::offline(Arc::clone(&midi), slot.clone(), true);
            let mut played = Vec::new();
            while played.len() < frames * 2 {
                let want = (callback * 2).min(frames * 2 - played.len());
                played.extend(source.by_ref().take(want));
            }
            assert_eq!(played, expected, "callbacks of {callback} frames");
        }
    }

    #[test]
    fn the_loop_flag_makes_the_source_infinite() {
        let Some(slot) = loaded_slot() else {
            return;
        };
        let source = MidiSource::offline(parse(&one_note_midi()), slot, true);
        let tail: Vec<f32> = source.skip(44_100 * 2 * 10).take(44_100).collect();
        assert_eq!(tail.len(), 44_100);
        assert!(peak(tail.into_iter()) > 0.01);
    }
}
