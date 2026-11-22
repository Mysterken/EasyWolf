//! MIDI background music: Standard MIDI Files synthesized through a SoundFont with `rustysynth` and
//! streamed as a `rodio` source.
//!
//! Synthesis runs on a thread of its own, a ring of blocks ahead of `rodio`'s mixer
//! ([`crate::block_ring`]), never on the simulation thread nor in the audio callback. The SoundFont
//! (tens of MB) is parsed once, on a background thread, when the first MIDI track starts; until it
//! is ready that track plays silence, then starts from its beginning.
//!
//! Which SoundFont plays is each front end's to decide; it hands the loader the candidates in
//! order ([`SoundFontCandidate`]), and the first that parses is used.

use std::cell::{OnceCell, RefCell};
use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rodio::Source;
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};

use crate::block_ring::{BlockProducer, BlockRing, Starved};

/// The synthesizer's output rate, in Hz, where the output's own rate is not known
/// ([`MidiSource::at_rate`] renders at another).
pub const MIDI_SAMPLE_RATE: u32 = SYNTH_SAMPLE_RATE as u32;
/// The lowest and highest rates the synthesizer renders at (`rustysynth` accepts 16 to 192 kHz).
const SYNTH_RATES: std::ops::RangeInclusive<u32> = 16_000..=192_000;
/// The synthesizer renders stereo.
pub const MIDI_CHANNELS: u16 = 2;
/// Environment variable naming the SoundFont to use, ahead of every other location.
pub const SOUNDFONT_ENV: &str = "EASYWOLF_SOUNDFONT";

const SYNTH_SAMPLE_RATE: i32 = 44_100;
/// Frames rendered per block (about 12 ms).
const BLOCK_FRAMES: usize = 512;

/// A SoundFont shared by every MIDI track: empty while it loads, then `Some(soundfont)`, or `None`
/// when it could not be loaded.
pub type SoundFontSlot = Arc<OnceLock<Option<Arc<SoundFont>>>>;

/// Where the bytes of a SoundFont come from, ready to be read on the loader's thread.
pub enum SoundFontInput {
    /// A file on the device's storage.
    File(PathBuf),
    /// Bytes already read.
    Bytes(Vec<u8>),
    /// Bytes built into the program.
    Static(&'static [u8]),
    /// Bytes the loader's thread fetches (an asset of an app package).
    Read(Box<dyn FnOnce() -> Option<Vec<u8>> + Send>),
}

/// A SoundFont the loader may use, with the name its warnings give it.
pub struct SoundFontCandidate {
    /// The name the loader's warnings give the SoundFont.
    pub description: String,
    /// Where the SoundFont is read from.
    pub input: SoundFontInput,
}

impl SoundFontCandidate {
    /// Creates a candidate.
    pub fn new(description: impl Into<String>, input: SoundFontInput) -> Self {
        Self {
            description: description.into(),
            input,
        }
    }

    fn load(self) -> Result<SoundFont, String> {
        match self.input {
            SoundFontInput::File(path) => load_soundfont(&mut BufReader::new(
                File::open(path).map_err(|error| error.to_string())?,
            )),
            SoundFontInput::Bytes(bytes) => load_soundfont(&mut Cursor::new(bytes)),
            SoundFontInput::Static(bytes) => load_soundfont(&mut Cursor::new(bytes)),
            SoundFontInput::Read(read) => {
                let bytes = read().ok_or("cannot read the asset")?;
                load_soundfont(&mut Cursor::new(bytes))
            }
        }
    }
}

/// Parses the SoundFont in `reader`.
///
/// # Errors
///
/// The reader fails or does not hold a SoundFont.
pub fn load_soundfont(reader: &mut impl Read) -> Result<SoundFont, String> {
    SoundFont::new(reader).map_err(|error| error.to_string())
}

/// What the loader's thread says of a SoundFont it could not use.
pub type Notice = fn(&str);

fn log_notice(message: &str) {
    log::warn!("{message}");
}

type Prepare = Box<dyn FnOnce() -> Vec<SoundFontCandidate>>;

/// Loads a SoundFont once, on a background thread, on first use.
pub struct SoundFontLoader {
    prepare: RefCell<Option<Prepare>>,
    notice: Notice,
    slot: OnceCell<SoundFontSlot>,
}

impl SoundFontLoader {
    /// A loader whose candidates `prepare` names, on the thread of the first
    /// [`slot`](Self::slot) call (the game's files are not `Send`: whatever reads them does it
    /// there, the parsing is what takes the time).
    pub fn new(prepare: impl FnOnce() -> Vec<SoundFontCandidate> + 'static) -> Self {
        Self {
            prepare: RefCell::new(Some(Box::new(prepare))),
            notice: log_notice,
            slot: OnceCell::new(),
        }
    }

    /// Where the loader's warnings go (the log by default).
    #[must_use]
    pub fn with_notice(mut self, notice: Notice) -> Self {
        self.notice = notice;
        self
    }

    /// The shared slot; the first call starts loading.
    pub fn slot(&self) -> SoundFontSlot {
        Arc::clone(self.slot.get_or_init(|| {
            let slot = SoundFontSlot::default();
            let candidates = self
                .prepare
                .borrow_mut()
                .take()
                .map(|prepare| prepare())
                .unwrap_or_default();
            let notice = self.notice;
            // Whoever runs first (the thread, else this call) takes the candidates.
            let candidates = Arc::new(Mutex::new(Some(candidates)));
            let load = {
                let (target, candidates) = (Arc::clone(&slot), Arc::clone(&candidates));
                move || {
                    let candidates = candidates.lock().ok().and_then(|mut found| found.take());
                    if let Some(candidates) = candidates {
                        fill_slot(&target, candidates, notice);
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

    /// Whether the first [`slot`](Self::slot) call has happened, that is whether anything has
    /// been read or parsed. A game that plays no MIDI keeps this `false` for its whole run, and
    /// the SoundFont stays unread.
    pub fn started(&self) -> bool {
        self.slot.get().is_some()
    }

    /// Whether loading finished and failed.
    pub fn failed(&self) -> bool {
        self.slot
            .get()
            .is_some_and(|slot| matches!(slot.get(), Some(None)))
    }
}

/// Loads the first of `candidates` that parses into `slot`; none leaves MIDI music skipped.
fn fill_slot(
    slot: &OnceLock<Option<Arc<SoundFont>>>,
    candidates: Vec<SoundFontCandidate>,
    notice: Notice,
) {
    let mut candidates = candidates.into_iter().peekable();
    let mut loaded = None;
    while let Some(candidate) = candidates.next() {
        let description = candidate.description.clone();
        match candidate.load() {
            Ok(soundfont) => {
                loaded = Some(Arc::new(soundfont));
                break;
            }
            Err(error) => {
                let then = if candidates.peek().is_some() {
                    "trying the next one"
                } else {
                    "MIDI music is skipped"
                };
                notice(&format!(
                    "cannot load SoundFont {description}: {error}; {then}"
                ));
            }
        }
    }
    let _ = slot.set(loaded);
}

/// Blocks the ring holds ahead of the audio callback: 3 blocks of 512 frames, about 35 ms of music
/// at 44.1 kHz (8 held it 93 ms behind the game, on top of the stream's own delay).
const RING_BLOCKS: usize = 3;

/// Renders a MIDI file through a SoundFont, one block at a time, on the ring's thread: the
/// synthesizer is built there too, so neither it nor a block costs the audio callback anything.
struct SynthBlocks {
    rate: u32,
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
            let rate = i32::try_from(self.rate).unwrap_or(SYNTH_SAMPLE_RATE);
            let settings = SynthesizerSettings::new(rate);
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

/// A MIDI file rendered as interleaved stereo `f32` samples at [`MIDI_SAMPLE_RATE`], or at the
/// output's own rate ([`Self::at_rate`]), so the mixer does not resample it. Silent while
/// the SoundFont loads; ends at once when it failed to load, and at the end of the track unless
/// looping.
///
/// The blocks are rendered ahead by a thread of their own ([`BlockRing`]), so the audio callback,
/// however small, only copies samples out.
pub struct MidiSource {
    rate: u32,
    midi: Arc<MidiFile>,
    soundfont: SoundFontSlot,
    looping: bool,
    starved: Starved,
    ring: Option<BlockRing>,
    finished: bool,
}

impl MidiSource {
    /// Plays `midi` with the SoundFont in `soundfont`; `looping` restarts it at its loop start
    /// (CC #111, else the beginning) after the end. A block that is late plays as silence: the
    /// audio callback never waits.
    pub fn new(midi: Arc<MidiFile>, soundfont: SoundFontSlot, looping: bool) -> Self {
        Self::with_starvation(midi, soundfont, looping, Starved::Silence)
    }

    /// Like [`Self::new`], for reading faster than real time: a late block is waited for.
    #[cfg(any(test, feature = "test-support"))]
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
            rate: MIDI_SAMPLE_RATE,
            midi,
            soundfont,
            looping,
            starved,
            ring: None,
            finished: false,
        }
    }

    /// The source rendering at `rate` Hz, the rate of the mixer it plays into (a phone's 48 kHz):
    /// the synthesizer renders the device's samples, and nothing between it and the speaker
    /// resamples them. A rate the synthesizer does not take keeps [`MIDI_SAMPLE_RATE`]. Before
    /// the first sample only.
    #[must_use]
    pub fn at_rate(mut self, rate: u32) -> Self {
        if SYNTH_RATES.contains(&rate) && self.ring.is_none() {
            self.rate = rate;
        }
        self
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
            rate: self.rate,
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
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        super::sources::channel_count(MIDI_CHANNELS)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        super::sources::sample_rate(self.rate)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Fixtures for the front ends' audio tests.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::path::PathBuf;

    /// A format 0 Standard MIDI File: middle C on piano for one beat at 120 BPM (0.5 s), then the
    /// end of the track.
    pub fn one_note_midi() -> Vec<u8> {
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

    /// A General MIDI SoundFont of the development host, if it has one.
    pub fn system_soundfont() -> Option<PathBuf> {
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

    /// Waits for `slot` to be filled by the loader's thread.
    pub fn wait_for(slot: &super::SoundFontSlot) {
        while slot.get().is_none() {
            std::thread::yield_now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{one_note_midi, system_soundfont, wait_for};
    use super::*;
    use pretty_assertions::assert_eq;
    use rustysynth::MidiFileLoopType;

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

    fn file_loader(path: &str) -> SoundFontLoader {
        let path = PathBuf::from(path);
        SoundFontLoader::new(move || {
            vec![SoundFontCandidate::new(
                path.display().to_string(),
                SoundFontInput::File(path),
            )]
        })
    }

    #[test]
    fn loader_reports_a_missing_file_as_failed() {
        let loader = file_loader("/nonexistent/easywolf.sf2");
        assert!(!loader.failed());
        let slot = loader.slot();
        wait_for(&slot);
        assert!(loader.failed());
        assert!(Arc::ptr_eq(&slot, &loader.slot()), "loaded once");
    }

    #[test]
    fn loader_reports_bytes_that_are_not_a_soundfont_as_failed() {
        let loader = SoundFontLoader::new(|| {
            vec![SoundFontCandidate::new(
                "bytes",
                SoundFontInput::Bytes(b"not a soundfont".to_vec()),
            )]
        });
        wait_for(&loader.slot());
        assert!(loader.failed());
    }

    #[test]
    fn an_asset_that_cannot_be_read_ends_in_silence_and_not_a_crash() {
        let loader = SoundFontLoader::new(|| {
            vec![SoundFontCandidate::new(
                "asset",
                SoundFontInput::Read(Box::new(|| None)),
            )]
        });
        let slot = loader.slot();
        wait_for(&slot);
        assert!(loader.failed());
        let mut source = MidiSource::new(parse(&one_note_midi()), slot, true);
        assert_eq!(source.next(), None);
    }

    #[test]
    fn the_first_candidate_that_parses_is_used() {
        let Some(path) = system_soundfont() else {
            return;
        };
        let loader = SoundFontLoader::new(move || {
            vec![
                SoundFontCandidate::new("gone", SoundFontInput::File("/nonexistent/a.sf2".into())),
                SoundFontCandidate::new("junk", SoundFontInput::Bytes(vec![1, 2, 3])),
                SoundFontCandidate::new("real", SoundFontInput::File(path)),
            ]
        });
        let slot = loader.slot();
        wait_for(&slot);
        assert!(!loader.failed());
        assert!(matches!(slot.get(), Some(Some(_))));
    }

    #[test]
    fn candidates_are_prepared_only_by_the_first_slot_call() {
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = std::rc::Rc::clone(&calls);
        let loader = SoundFontLoader::new(move || {
            counted.set(counted.get() + 1);
            Vec::new()
        });
        assert_eq!(calls.get(), 0, "nothing is read before it is wanted");
        wait_for(&loader.slot());
        let _ = loader.slot();
        assert_eq!(calls.get(), 1);
        assert!(loader.failed(), "no candidate is a failure");
    }

    #[test]
    fn reports_stereo_at_44_1_khz_and_plays_silence_while_loading() {
        let source = MidiSource::new(parse(&one_note_midi()), SoundFontSlot::default(), false);
        assert_eq!(source.channels().get(), 2);
        assert_eq!(source.sample_rate().get(), 44_100);
        assert_eq!(source.total_duration(), None);
        let samples: Vec<f32> = source.take(44_100 * 2 * 2).collect();
        assert_eq!(samples.len(), 44_100 * 2 * 2);
        assert_eq!(peak(samples.into_iter()), 0.0);
    }

    #[test]
    fn a_source_renders_at_the_output_rate_it_is_given() {
        let at = |rate| {
            MidiSource::new(parse(&one_note_midi()), SoundFontSlot::default(), false)
                .at_rate(rate)
                .sample_rate()
                .get()
        };
        assert_eq!(at(48_000), 48_000);
        assert_eq!(at(96_000), 96_000);
        // A rate the synthesizer does not take keeps the default.
        assert_eq!(at(8_000), MIDI_SAMPLE_RATE);
        assert_eq!(at(0), MIDI_SAMPLE_RATE);
        let Some(slot) = loaded_slot() else {
            return;
        };
        // The one note lasts half a second and a release: as many samples per second as the rate.
        let source = MidiSource::offline(parse(&one_note_midi()), slot, false).at_rate(48_000);
        let samples: Vec<f32> = source.collect();
        assert!(samples.len() >= 48_000, "{} samples", samples.len());
        assert!(samples.len() < 48_000 * 2, "{} samples", samples.len());
        assert!(peak(samples.into_iter()) > 0.01);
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
