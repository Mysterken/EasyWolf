//! MIDI background music: Standard MIDI Files synthesized through a
//! SoundFont with `rustysynth` and streamed as a `rodio` source.
//!
//! Synthesis runs inside rodio's mixer thread (the [`MidiSource`] renders
//! as it is pulled), never on the simulation thread. The SoundFont (about
//! 140 MB for `FluidR3_GM`) is loaded once, on a background thread, when the
//! first MIDI track starts; until it is ready that track plays silence, then
//! starts from its beginning.

use std::cell::OnceCell;
use std::fs::File;
use std::io::BufReader;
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

/// The SoundFont to use: `EASYWOLF_SOUNDFONT`, else a `.sf2` in the game
/// folder (the data directory's parent), else one in the data directory,
/// else a system SoundFont.
pub fn find_soundfont(data_dir: Option<&Path>) -> Option<PathBuf> {
    let env = std::env::var_os(SOUNDFONT_ENV).map(PathBuf::from);
    if let Some(path) = env.as_deref().filter(|path| !path.is_file()) {
        eprintln!(
            "warning: {SOUNDFONT_ENV}={} is not a file; searching elsewhere",
            path.display()
        );
    }
    first_soundfont(env, data_dir, SYSTEM_SOUNDFONTS)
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
    path: PathBuf,
    slot: OnceCell<SoundFontSlot>,
}

impl SoundFontLoader {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            slot: OnceCell::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The shared slot; the first call starts loading.
    pub fn slot(&self) -> SoundFontSlot {
        Arc::clone(self.slot.get_or_init(|| {
            let slot = SoundFontSlot::default();
            let path = self.path.clone();
            let target = Arc::clone(&slot);
            let spawned = std::thread::Builder::new()
                .name("soundfont-loader".to_owned())
                .spawn(move || fill_slot(&target, &path));
            if spawned.is_err() {
                // No thread: load here, accepting the one-time hitch.
                fill_slot(&slot, &self.path);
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

fn fill_slot(slot: &OnceLock<Option<Arc<SoundFont>>>, path: &Path) {
    let soundfont = load_soundfont(path)
        .map_err(|error| {
            eprintln!(
                "warning: cannot load SoundFont {}: {error}; MIDI music is skipped",
                path.display()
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

    /// The system SoundFont, loaded once for every test; `None` (the test
    /// skips) when there is none.
    pub(crate) fn test_soundfont() -> Option<Arc<SoundFont>> {
        static SOUNDFONT: OnceLock<Option<Arc<SoundFont>>> = OnceLock::new();
        let soundfont = SOUNDFONT.get_or_init(|| {
            let path = find_soundfont(None)?;
            Some(Arc::new(load_soundfont(&path).ok()?))
        });
        if soundfont.is_none() {
            eprintln!("skipped: no SoundFont found");
        }
        soundfont.clone()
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
        let loader = SoundFontLoader::new(PathBuf::from("/nonexistent/easywolf.sf2"));
        assert!(!loader.failed());
        let slot = loader.slot();
        while slot.get().is_none() {
            std::thread::yield_now();
        }
        assert!(loader.failed());
        assert!(Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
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
