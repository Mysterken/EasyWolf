//! The sounds of a game, found, decoded and cached for the native front ends: sound effects
//! decoded once to PCM, music kept encoded and looped from its bytes (or from its file's own loop
//! tags), MIDI synthesized through the SoundFont.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use rodio::source::ChannelVolume;
use rodio::{Decoder, Source};
use rustysynth::{MidiFile, MidiFileLoopType};
use wolf_core::BgmTrack;

use super::midi::{MidiSource, SOUNDFONT_ENV, SoundFontLoader};
use super::sources::{
    BGM_CACHE_LIMIT, BgmSource, DecodedSound, SOUND_CACHE_LIMIT, SoundBytes, TaggedLoop, is_midi,
    pan_gains,
};

/// Key of the warning given when MIDI music has no SoundFont.
pub const NO_SOUNDFONT: &str = "<no SoundFont>";

/// Where a front end keeps the files of the game it plays.
pub trait SoundFiles {
    /// The keys (paths) the file `relative` may be stored under, best first: `relative` itself,
    /// else its file name in the `fallback` folder. Empty when the game has none of them.
    fn candidates(&self, relative: &str, fallback: &str) -> Vec<String>;

    /// The bytes of the file stored under `key`, or why they cannot be read.
    ///
    /// # Errors
    ///
    /// The file is missing or unreadable.
    fn read(&self, key: &str) -> Result<Vec<u8>, String>;

    /// A file that cannot be played, given once per file (`message` names it).
    fn unplayable(&self, message: &str) {
        log::warn!("{message}");
    }

    /// A warning given once per `key` (MIDI music without a SoundFont).
    fn warn(&self, message: &str) {
        log::warn!("{message}");
    }
}

/// The sounds of the game `F` holds the files of.
pub struct SoundLibrary<F> {
    /// The files the sounds are read from.
    pub files: F,
    soundfont: Option<SoundFontLoader>,
    /// Sound effects by file, decoded on first play.
    cache: RefCell<HashMap<String, DecodedSound>>,
    /// Encoded music files, which play looped from the bytes.
    music_bytes: RefCell<HashMap<String, SoundBytes>>,
    /// Warnings already given (unplayable files by name), so each is given once.
    reported: RefCell<HashSet<String>>,
    /// The rate MIDI music is synthesized at: the output mixer's ([`Self::set_midi_rate`]).
    midi_rate: Cell<u32>,
}

impl<F: SoundFiles> SoundLibrary<F> {
    /// Creates a library over `files`, with no SoundFont.
    pub fn new(files: F) -> Self {
        Self {
            files,
            soundfont: None,
            cache: RefCell::new(HashMap::new()),
            music_bytes: RefCell::new(HashMap::new()),
            reported: RefCell::new(HashSet::new()),
            midi_rate: Cell::new(super::MIDI_SAMPLE_RATE),
        }
    }

    /// Synthesizes MIDI music at `rate` Hz, the rate the output mixes at (the device's native
    /// rate), instead of [`super::MIDI_SAMPLE_RATE`]: then nothing resamples it on its way to the
    /// speaker. A rate the synthesizer does not take keeps the default. Takes effect from the
    /// next MIDI track on, so a front end whose output opens after the library is made can set it
    /// then.
    pub fn set_midi_rate(&self, rate: u32) {
        self.midi_rate.set(rate);
    }

    /// Synthesizes MIDI with the SoundFont `loader` loads; without one MIDI music is skipped.
    pub fn set_soundfont(&mut self, loader: Option<SoundFontLoader>) {
        self.soundfont = loader;
    }

    /// The loader of the SoundFont MIDI music uses, if any.
    pub fn soundfont(&self) -> Option<&SoundFontLoader> {
        self.soundfont.as_ref()
    }

    /// How many sound effects are decoded and kept.
    pub fn cached_sounds(&self) -> usize {
        self.cache.borrow().len()
    }

    /// How many encoded music files are kept.
    pub fn cached_music(&self) -> usize {
        self.music_bytes.borrow().len()
    }

    /// The sound effect at `relative` decoded to PCM, or `None` (reported once) when it is missing
    /// or not a format `rodio` decodes (MIDI included). Decoded on first use only.
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<DecodedSound> {
        let candidates = self.files.candidates(relative, fallback);
        if let Some(sound) = candidates
            .iter()
            .find_map(|path| self.cache.borrow().get(path).cloned())
        {
            return Some(sound);
        }
        let (path, bytes) = self.read(relative, candidates)?;
        let decoder = Decoder::new(Cursor::new(bytes))
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()?;
        let (channels, sample_rate) = (decoder.channels().get(), decoder.sample_rate().get());
        let samples: Vec<f32> = decoder.collect();
        let sound = DecodedSound {
            channels,
            sample_rate,
            samples: samples.into(),
        };
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= SOUND_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(path, sound.clone());
        Some(sound)
    }

    /// `bgm` as a looping source with its volume and pitch, or `None` (reported once) when it
    /// cannot play. MIDI without a SoundFont gives one warning for all tracks.
    pub fn bgm_source(&self, bgm: &BgmTrack) -> Option<BgmSource> {
        let source: BgmSource = if is_midi(&bgm.file) {
            Box::new(self.midi(&bgm.file)?)
        } else {
            let bytes = self.bytes(&bgm.file, "BGM")?;
            // A loop start of 0 takes the loop points from the file's tags.
            match (bgm.loop_start == 0)
                .then(|| TaggedLoop::new(&bytes))
                .flatten()
            {
                Some(tagged) => Box::new(tagged),
                None => match Decoder::new_looped(Cursor::new(bytes)) {
                    Ok(looped) => Box::new(looped),
                    Err(error) => {
                        self.report(&bgm.file, &error.to_string());
                        return None;
                    }
                },
            }
        };
        let source = source.amplify(bgm.volume).speed(bgm.pitch);
        let source: BgmSource = match u64::try_from(bgm.start) {
            Ok(ms @ 1..) if !is_midi(&bgm.file) => {
                Box::new(source.skip_duration(std::time::Duration::from_millis(ms)))
            }
            _ => Box::new(source),
        };
        if bgm.pan == 0.0 || is_midi(&bgm.file) {
            return Some(source);
        }
        let (left, right) = pan_gains(bgm.pan);
        Some(Box::new(ChannelVolume::new(source, vec![left, right])))
    }

    /// The MIDI file at `relative` as a looping source. WOLF plays MIDI through
    /// `GuruGuruSMF4.dll` with its loop flag, and CC #111 marks the loop start, as in RPG Maker.
    pub fn midi(&self, relative: &str) -> Option<MidiSource> {
        let Some(loader) = &self.soundfont else {
            self.warn_once(
                NO_SOUNDFONT,
                &format!(
                    "no SoundFont found; MIDI music is skipped (set {SOUNDFONT_ENV} to a .sf2 file)"
                ),
            );
            return None;
        };
        if loader.failed() {
            return None;
        }
        let midi = self.parse_midi(relative)?;
        Some(MidiSource::new(Arc::new(midi), loader.slot(), true).at_rate(self.midi_rate.get()))
    }

    /// The MIDI file at `relative`, with CC #111 as its loop start.
    pub fn parse_midi(&self, relative: &str) -> Option<MidiFile> {
        let bytes = self.bytes(relative, "BGM")?;
        MidiFile::new_with_loop_type(&mut Cursor::new(&bytes[..]), MidiFileLoopType::RpgMaker)
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()
    }

    /// Music file bytes, cached.
    pub fn bytes(&self, relative: &str, fallback: &str) -> Option<SoundBytes> {
        let candidates = self.files.candidates(relative, fallback);
        if let Some(bytes) = candidates
            .iter()
            .find_map(|path| self.music_bytes.borrow().get(path).map(Arc::clone))
        {
            return Some(bytes);
        }
        let (path, bytes) = self.read(relative, candidates)?;
        let bytes: SoundBytes = bytes.into();
        let mut cache = self.music_bytes.borrow_mut();
        if cache.len() >= BGM_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(path, Arc::clone(&bytes));
        Some(bytes)
    }

    /// The first of `candidates` the game has, with its key; `None` (reported once) when none
    /// does. An Ogg file's comments that are not UTF-8 are made ASCII: the decoder refuses them.
    fn read(&self, relative: &str, candidates: Vec<String>) -> Option<(String, Vec<u8>)> {
        let mut why = "file not found".to_owned();
        for key in candidates {
            match self.files.read(&key) {
                Ok(bytes) => return Some((key, crate::vorbis_comments::repaired(bytes))),
                Err(error) => why = error,
            }
        }
        self.report(relative, &why);
        None
    }

    /// The files and keys warned of so far, in order of name.
    pub fn reported(&self) -> Vec<String> {
        let mut reported: Vec<String> = self.reported.borrow().iter().cloned().collect();
        reported.sort();
        reported
    }

    /// Reports `file` as unplayable, once.
    pub fn report(&self, file: &str, reason: &str) {
        if self.reported.borrow_mut().insert(file.to_owned()) {
            self.files
                .unplayable(&format!("cannot play {file}: {reason}"));
        }
    }

    /// Gives `message` once per `key`.
    pub fn warn_once(&self, key: &str, message: &str) {
        if self.reported.borrow_mut().insert(key.to_owned()) {
            self.files.warn(message);
        }
    }
}
