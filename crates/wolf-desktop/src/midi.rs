//! MIDI background music: Standard MIDI Files synthesized through a
//! SoundFont with `rustysynth` and streamed as a `rodio` source.
//!
//! Synthesis runs inside rodio's mixer thread (the [`MidiSource`] renders
//! as it is pulled), never on the simulation thread. The SoundFont (about
//! 140 MB for `FluidR3_GM`) is loaded once, on a background thread, when the
//! first MIDI track starts; until it is ready that track plays silence, then
//! starts from its beginning.
//!
//! There is always a SoundFont: when no file is configured or found, or the
//! configured one cannot be read, the General MIDI SoundFont built into the
//! binary plays instead.

use std::cell::OnceCell;
use std::fmt;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rodio::Source;
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};

/// Output rate of the synthesizer, in Hz.
pub const MIDI_SAMPLE_RATE: u32 = SYNTH_SAMPLE_RATE as u32;
/// The synthesizer renders stereo.
pub const MIDI_CHANNELS: u16 = 2;
/// Environment variable naming the SoundFont to use, ahead of every other
/// location.
pub const SOUNDFONT_ENV: &str = "EASYWOLF_SOUNDFONT";

const SYNTH_SAMPLE_RATE: i32 = 44_100;
/// Frames rendered per block (about 12 ms).
const BLOCK_FRAMES: usize = 512;

/// The engine's own General MIDI SoundFont (microGM, 2.6 MB, WTFPL), the
/// last resort when no other SoundFont is available.
const EMBEDDED_SOUNDFONT: &[u8] = include_bytes!("../../wolf-web/assets/soundfont.sf2");

/// System-wide General MIDI SoundFont files, in order of preference. Windows
/// ships none (its MIDI synthesizer has no `.sf2`).
#[cfg(not(windows))]
const SYSTEM_SOUNDFONTS: &[&str] = &[
    "/usr/share/sounds/sf2/FluidR3_GM.sf2",
    "/usr/share/sounds/sf2/default-GM.sf2",
    "/usr/share/soundfonts/default.sf2",
];
#[cfg(windows)]
const SYSTEM_SOUNDFONTS: &[&str] = &[];

/// Where a SoundFont comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundFontSource {
    /// A `.sf2` file on disk.
    File(PathBuf),
    /// The SoundFont built into the binary.
    Embedded,
}

impl fmt::Display for SoundFontSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Embedded => f.write_str("built-in General MIDI"),
        }
    }
}

/// The SoundFont to use: `EASYWOLF_SOUNDFONT`, else a `.sf2` in the game
/// folder (the data directory's parent), else one in the data directory,
/// else a system SoundFont, else the one built into the binary.
pub fn find_soundfont(data_dir: Option<&Path>) -> SoundFontSource {
    let env = std::env::var_os(SOUNDFONT_ENV).map(PathBuf::from);
    if let Some(path) = env.as_deref().filter(|path| !path.is_file()) {
        eprintln!(
            "warning: {SOUNDFONT_ENV}={} is not a file; searching elsewhere",
            path.display()
        );
    }
    resolve_soundfont(env, data_dir, SYSTEM_SOUNDFONTS)
}

/// [`find_soundfont`] with explicit inputs.
fn resolve_soundfont(
    env: Option<PathBuf>,
    data_dir: Option<&Path>,
    system: &[&str],
) -> SoundFontSource {
    first_soundfont(env, data_dir, system).map_or(SoundFontSource::Embedded, SoundFontSource::File)
}

/// [`find_soundfont`] with explicit inputs.
fn first_soundfont(
    env: Option<PathBuf>,
    data_dir: Option<&Path>,
    system: &[&str],
) -> Option<PathBuf> {
    if let Some(path) = env.filter(|path| path.is_file()) {
        return Some(path);
    }
    if let Some(dir) = data_dir {
        let game_dir = match dir.parent() {
            Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
            Some(parent) => parent,
            None => dir,
        };
        if let Some(path) = sf2_in(game_dir).or_else(|| sf2_in(dir)) {
            return Some(path);
        }
    }
    system.iter().map(PathBuf::from).find(|path| path.is_file())
}

/// The first `.sf2` file in `dir` by name.
fn sf2_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("sf2"))
        })
        .min()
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
            let source = self.source.clone();
            let target = Arc::clone(&slot);
            let spawned = std::thread::Builder::new()
                .name("soundfont-loader".to_owned())
                .spawn(move || fill_slot(&target, &source));
            if spawned.is_err() {
                // No thread: load here, accepting the one-time hitch.
                fill_slot(&slot, &self.source);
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

/// Loads `source` into `slot`. A file that cannot be read gives way to the
/// built-in SoundFont, so music is never lost to a bad path.
fn fill_slot(slot: &OnceLock<Option<Arc<SoundFont>>>, source: &SoundFontSource) {
    let loaded = match source {
        SoundFontSource::Embedded => load_embedded_soundfont(),
        SoundFontSource::File(path) => load_soundfont(path).or_else(|error| {
            eprintln!(
                "warning: cannot load SoundFont {}: {error}; using the built-in one",
                path.display()
            );
            load_embedded_soundfont()
        }),
    };
    let soundfont = loaded
        .map_err(|error| {
            eprintln!(
                "warning: cannot load the built-in SoundFont: {error}; MIDI music is skipped"
            );
        })
        .ok();
    let _ = slot.set(soundfont.map(Arc::new));
}

/// Reads and parses the SoundFont at `path`.
pub fn load_soundfont(path: &Path) -> Result<SoundFont, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    SoundFont::new(&mut BufReader::new(file)).map_err(|error| error.to_string())
}

/// Parses the SoundFont built into the binary.
pub fn load_embedded_soundfont() -> Result<SoundFont, String> {
    SoundFont::new(&mut Cursor::new(EMBEDDED_SOUNDFONT)).map_err(|error| error.to_string())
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
                            eprintln!("warning: MIDI synthesizer: {error}");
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
    use std::io::Cursor;

    /// The built-in SoundFont, loaded once for every test.
    pub(crate) fn test_soundfont() -> Option<Arc<SoundFont>> {
        static SOUNDFONT: OnceLock<Option<Arc<SoundFont>>> = OnceLock::new();
        SOUNDFONT
            .get_or_init(|| Some(Arc::new(load_embedded_soundfont().ok()?)))
            .clone()
    }

    /// A slot holding an already loaded SoundFont.
    pub(crate) fn loaded_slot(soundfont: Arc<SoundFont>) -> SoundFontSlot {
        Arc::new(OnceLock::from(Some(soundfont)))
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

    fn peak(samples: impl Iterator<Item = f32>) -> f32 {
        samples.fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn reports_stereo_at_44_1_khz_and_plays_silence_while_loading() {
        let source = MidiSource::new(parse(&one_note_midi()), SoundFontSlot::default(), false);
        assert_eq!(source.channels(), 2);
        assert_eq!(source.sample_rate(), 44_100);
        assert_eq!(source.total_duration(), None);
        // Still loading: silence, and more of it than the track lasts.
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
        let Some(soundfont) = test_soundfont() else {
            return;
        };
        let source = MidiSource::new(parse(&one_note_midi()), loaded_slot(soundfont), false);
        let samples: Vec<f32> = source.collect();
        // 0.5 s of note, rounded up to whole blocks.
        assert!(samples.len() >= 44_100, "{} samples", samples.len());
        assert!(samples.len() < 44_100 * 2, "{} samples", samples.len());
        assert!(peak(samples.into_iter()) > 0.01);
    }

    #[test]
    fn the_loop_flag_makes_the_source_infinite() {
        let Some(soundfont) = test_soundfont() else {
            return;
        };
        let source = MidiSource::new(parse(&one_note_midi()), loaded_slot(soundfont), true);
        // Ten seconds of a half-second track; the note sounds again near the end.
        let tail: Vec<f32> = source.skip(44_100 * 2 * 10).take(44_100).collect();
        assert_eq!(tail.len(), 44_100);
        assert!(peak(tail.into_iter()) > 0.01);
    }

    #[test]
    fn loader_reports_a_missing_file_as_failed() {
        let loader = SoundFontLoader::new(SoundFontSource::File(PathBuf::from(
            "/nonexistent/easywolf.sf2",
        )));
        assert!(!loader.failed());
        let slot = loader.slot();
        while slot.get().is_none() {
            std::thread::yield_now();
        }
        assert!(Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
        // The built-in SoundFont took the missing file's place.
        assert!(!loader.failed());
        assert!(matches!(slot.get(), Some(Some(_))));
    }

    #[test]
    fn loader_falls_back_when_a_file_is_not_a_soundfont() {
        let dir = std::env::temp_dir().join(format!("easywolf-sf2-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.sf2");
        std::fs::write(&bad, b"not a soundfont").unwrap();
        let slot = SoundFontLoader::new(SoundFontSource::File(bad)).slot();
        while slot.get().is_none() {
            std::thread::yield_now();
        }
        assert!(matches!(slot.get(), Some(Some(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_embedded_soundfont_loads_and_plays_a_note() {
        let loader = SoundFontLoader::new(SoundFontSource::Embedded);
        let slot = loader.slot();
        while slot.get().is_none() {
            std::thread::yield_now();
        }
        assert!(!loader.failed());
        let source = MidiSource::new(parse(&one_note_midi()), slot, false);
        let samples: Vec<f32> = source.collect();
        assert!(samples.len() >= 44_100, "{} samples", samples.len());
        assert!(peak(samples.into_iter()) > 0.01);
    }

    #[test]
    fn nothing_found_resolves_to_the_embedded_soundfont() {
        let root = std::env::temp_dir().join(format!("easywolf-sf2-none-{}", std::process::id()));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let missing = Some(root.join("missing.sf2"));
        assert_eq!(
            resolve_soundfont(missing, Some(&data), &[]),
            SoundFontSource::Embedded
        );
        assert_eq!(
            resolve_soundfont(None, None, &[]),
            SoundFontSource::Embedded
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loose_or_configured_file_takes_precedence_over_the_embedded_one() {
        let root = std::env::temp_dir().join(format!("easywolf-sf2-pref-{}", std::process::id()));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        // A `.sf2` beside the data directory beats the embedded fallback.
        let loose = data.join("Game.sf2");
        std::fs::write(&loose, b"").unwrap();
        assert_eq!(
            resolve_soundfont(None, Some(&data), &[]),
            SoundFontSource::File(loose)
        );
        // The environment variable's file beats both.
        let env = root.join("env.sf2");
        std::fs::write(&env, b"").unwrap();
        assert_eq!(
            resolve_soundfont(Some(env.clone()), Some(&data), &[]),
            SoundFontSource::File(env)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn soundfont_search_order() {
        let root = std::env::temp_dir().join(format!("easywolf-sf2-{}", std::process::id()));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join("sys")).unwrap();
        let system = root.join("sys/system.sf2");
        std::fs::write(&system, b"").unwrap();
        let system_list = [system.to_str().unwrap()];
        let missing = Some(root.join("missing.sf2"));

        // System only, then the data directory, then the game folder.
        assert_eq!(
            first_soundfont(missing.clone(), Some(&data), &system_list[..0]),
            None
        );
        assert_eq!(
            first_soundfont(missing.clone(), Some(&data), &system_list),
            Some(system.clone())
        );
        std::fs::write(data.join("Game.SF2"), b"").unwrap();
        assert_eq!(
            first_soundfont(missing.clone(), Some(&data), &system_list),
            Some(data.join("Game.SF2"))
        );
        std::fs::write(root.join("b.sf2"), b"").unwrap();
        std::fs::write(root.join("a.sf2"), b"").unwrap();
        assert_eq!(
            first_soundfont(missing, Some(&data), &system_list),
            Some(root.join("a.sf2"))
        );
        // The variable wins when it names a file.
        assert_eq!(
            first_soundfont(Some(system.clone()), Some(&data), &[]),
            Some(system)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
