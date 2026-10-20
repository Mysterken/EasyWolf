// crates/wolf-android/src/midi.rs
//! MIDI background music: Standard MIDI Files synthesized through a
//! SoundFont with `rustysynth` and streamed as a `rodio` source.
//!
//! Synthesis runs inside rodio's mixer thread (the [`MidiSource`] renders as
//! it is pulled), never on the simulation thread. The SoundFont (tens of MB)
//! is parsed once, on a background thread, when the first MIDI track starts;
//! until it is ready that track plays silence, then starts from its
//! beginning.

use std::cell::OnceCell;
use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rodio::Source;
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};
use wolf_host::GameFiles;

/// Output rate of the synthesizer, in Hz.
pub const MIDI_SAMPLE_RATE: u32 = SYNTH_SAMPLE_RATE as u32;
/// The synthesizer renders stereo.
pub const MIDI_CHANNELS: u16 = 2;
/// Environment variable naming the SoundFont to use, ahead of every other
/// location.
pub const SOUNDFONT_ENV: &str = "EASYWOLF_SOUNDFONT";
/// The folder a user sideloads games and a SoundFont into.
pub const EXTERNAL_ROOT: &str = "/sdcard/EasyWolf";
/// The SoundFont's file name beside a game, in the external root and in the
/// APK.
const SOUNDFONT_FILE: &str = "soundfont.sf2";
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
}

impl PartialEq for SoundFontSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (Self::Bundled(files, a), Self::Bundled(other_files, b)) => {
                Rc::ptr_eq(files, other_files) && a == b
            }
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
        }
    }
}

/// The SoundFont to use: `EASYWOLF_SOUNDFONT`, else one in the sideloaded
/// game folder, else the external root, else the APK's.
pub fn find_soundfont(
    files: Option<&Rc<dyn GameFiles>>,
    data_dir: Option<&Path>,
) -> Option<SoundFontSource> {
    let env = std::env::var_os(SOUNDFONT_ENV).map(PathBuf::from);
    if let Some(path) = env.as_deref().filter(|path| !path.is_file()) {
        log::warn!(
            "{SOUNDFONT_ENV}={} is not a file; searching elsewhere",
            path.display()
        );
    }
    first_soundfont(env, files, data_dir, Path::new(EXTERNAL_ROOT))
}

/// [`find_soundfont`] with explicit inputs. `data_dir` is the sideloaded
/// `Data` folder, so its parent is the game folder.
fn first_soundfont(
    env: Option<PathBuf>,
    files: Option<&Rc<dyn GameFiles>>,
    data_dir: Option<&Path>,
    external_root: &Path,
) -> Option<SoundFontSource> {
    let game_dir = data_dir.and_then(Path::parent);
    let sideloaded = game_dir
        .map(|dir| dir.join(SOUNDFONT_FILE))
        .into_iter()
        .chain(data_dir.map(|dir| dir.join(SOUNDFONT_FILE)))
        .chain([external_root.join(SOUNDFONT_FILE)]);
    env.into_iter()
        .chain(sideloaded)
        .find(|path| path.is_file())
        .map(SoundFontSource::File)
        .or_else(|| bundled_soundfont(files?))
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

/// A MIDI file rendered as interleaved stereo `f32` samples at
/// [`MIDI_SAMPLE_RATE`]. Silent while the SoundFont loads; ends at once
/// when it failed to load, and at the end of the track unless looping.
pub struct MidiSource {
    midi: Arc<MidiFile>,
    soundfont: SoundFontSlot,
    looping: bool,
    sequencer: Option<MidiFileSequencer>,
    left: Vec<f32>,
    right: Vec<f32>,
    /// One rendered block, interleaved left / right.
    buffer: Vec<f32>,
    position: usize,
    finished: bool,
}

impl MidiSource {
    /// Plays `midi` with the SoundFont in `soundfont`; `looping` restarts it
    /// at its loop start (CC #111, else the beginning) after the end.
    pub fn new(midi: Arc<MidiFile>, soundfont: SoundFontSlot, looping: bool) -> Self {
        Self {
            midi,
            soundfont,
            looping,
            sequencer: None,
            left: vec![0.0; BLOCK_FRAMES],
            right: vec![0.0; BLOCK_FRAMES],
            buffer: vec![0.0; BLOCK_FRAMES * 2],
            position: BLOCK_FRAMES * 2,
            finished: false,
        }
    }

    /// Renders the next block into `buffer`; `false` when the source ended.
    fn fill(&mut self) -> bool {
        if self.finished {
            return false;
        }
        if self.sequencer.is_none() {
            match self.soundfont.get() {
                None => {
                    self.buffer.fill(0.0);
                    self.position = 0;
                    return true;
                }
                Some(None) => {
                    self.finished = true;
                    return false;
                }
                Some(Some(soundfont)) => {
                    let settings = SynthesizerSettings::new(SYNTH_SAMPLE_RATE);
                    match Synthesizer::new(soundfont, &settings) {
                        Ok(synthesizer) => {
                            let mut sequencer = MidiFileSequencer::new(synthesizer);
                            sequencer.play(&self.midi, self.looping);
                            self.sequencer = Some(sequencer);
                        }
                        Err(error) => {
                            log::warn!("MIDI synthesizer: {error}");
                            self.finished = true;
                            return false;
                        }
                    }
                }
            }
        }
        let Some(sequencer) = self.sequencer.as_mut() else {
            return false;
        };
        if !self.looping && sequencer.end_of_sequence() {
            self.finished = true;
            return false;
        }
        sequencer.render(&mut self.left, &mut self.right);
        for ([left, right], (l, r)) in self
            .buffer
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(self.left.iter().zip(&self.right))
        {
            (*left, *right) = (*l, *r);
        }
        self.position = 0;
        true
    }
}

impl Iterator for MidiSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.position >= self.buffer.len() && !self.fill() {
            return None;
        }
        let sample = self.buffer.get(self.position).copied();
        self.position += 1;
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

    #[test]
    fn soundfont_search_order() {
        let root = temp_dir("sf2-order");
        let game = root.join("game");
        let data = game.join("Data");
        let external = root.join("sdcard");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        let apk = bundled(&["soundfont.sf2"]);
        let env = root.join("env.sf2");
        let missing_env = Some(root.join("missing.sf2"));
        let find =
            |env: Option<PathBuf>, files: Option<&Rc<dyn GameFiles>>, data: Option<&Path>| {
                first_soundfont(env, files, data, &external)
            };

        // Only the bundled one is left.
        assert_eq!(
            find(missing_env.clone(), Some(&apk), Some(&data)),
            Some(SoundFontSource::Bundled(apk.clone(), "soundfont.sf2"))
        );
        // Nothing anywhere.
        assert_eq!(find(None, None, Some(&data)), None);
        // The external root beats the bundled one.
        std::fs::write(external.join("soundfont.sf2"), b"").unwrap();
        assert_eq!(
            find(missing_env.clone(), Some(&apk), Some(&data)),
            Some(SoundFontSource::File(external.join("soundfont.sf2")))
        );
        // `<game_dir>/Data/soundfont.sf2`, then `<game_dir>/soundfont.sf2`.
        std::fs::write(data.join("soundfont.sf2"), b"").unwrap();
        assert_eq!(
            find(missing_env.clone(), Some(&apk), Some(&data)),
            Some(SoundFontSource::File(data.join("soundfont.sf2")))
        );
        std::fs::write(game.join("soundfont.sf2"), b"").unwrap();
        assert_eq!(
            find(missing_env.clone(), Some(&apk), Some(&data)),
            Some(SoundFontSource::File(game.join("soundfont.sf2")))
        );
        // The variable wins when it names a file.
        std::fs::write(&env, b"").unwrap();
        assert_eq!(
            find(Some(env.clone()), Some(&apk), Some(&data)),
            Some(SoundFontSource::File(env))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_apk_may_keep_the_soundfont_in_its_data_folder() {
        let root = temp_dir("sf2-apk");
        let apk = bundled(&["Data/soundfont.sf2"]);
        assert_eq!(
            first_soundfont(None, Some(&apk), None, &root),
            Some(SoundFontSource::Bundled(apk.clone(), "Data/soundfont.sf2"))
        );
        let other = bundled(&["Data/other.sf2", "SE/soundfont.sf2"]);
        assert_eq!(first_soundfont(None, Some(&other), None, &root), None);
        let _ = std::fs::remove_dir_all(&root);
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
        let samples: Vec<f32> = MidiSource::new(parse(&one_note_midi()), slot, false).collect();
        assert!(samples.len() >= 44_100, "{} samples", samples.len());
        assert!(samples.len() < 44_100 * 2, "{} samples", samples.len());
        assert!(peak(samples.into_iter()) > 0.01);
    }

    #[test]
    fn the_loop_flag_makes_the_source_infinite() {
        let Some(slot) = loaded_slot() else {
            return;
        };
        let source = MidiSource::new(parse(&one_note_midi()), slot, true);
        let tail: Vec<f32> = source.skip(44_100 * 2 * 10).take(44_100).collect();
        assert_eq!(tail.len(), 44_100);
        assert!(peak(tail.into_iter()) > 0.01);
    }
}
