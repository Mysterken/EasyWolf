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

use super::effects::{EffectSource, Long, Opener, decode_all, is_long, open};
use super::midi::{MidiSource, SOUNDFONT_ENV, SoundFontLoader};
use super::sources::{
    BGM_CACHE_LIMIT, BgmSource, DecodedSound, PcmSource, SOUND_CACHE_LIMIT, SoundBytes, TaggedLoop,
    is_midi, pan_gains,
};

/// Key of the warning given when MIDI music has no SoundFont.
pub const NO_SOUNDFONT: &str = "<no SoundFont>";

/// What is kept of a sound effect.
enum Kept {
    Decoded(DecodedSound),
    /// A long one, decoded each time as it plays.
    Long(Long),
}

impl Kept {
    /// What it takes in memory.
    fn size(&self) -> usize {
        match self {
            Self::Decoded(sound) => size_of_val(&*sound.samples),
            Self::Long(long) => long.size(),
        }
    }

    /// Whether nothing is playing it.
    fn is_idle(&self) -> bool {
        match self {
            Self::Decoded(sound) => Arc::strong_count(&sound.samples) == 1,
            Self::Long(long) => Arc::strong_count(&long.bytes) == 1,
        }
    }
}

/// A kept effect and when it was last asked for.
struct Entry {
    kept: Kept,
    used: u64,
}

/// Drops idle effects, the one asked for longest ago first, until the rest take no more than
/// `room` bytes or all of them are playing.
fn make_room(cache: &mut HashMap<String, Entry>, room: usize) {
    let mut held: usize = cache.values().map(|entry| entry.kept.size()).sum();
    while held > room {
        let Some(path) = cache
            .iter()
            .filter(|(_, entry)| entry.kept.is_idle())
            .min_by_key(|(_, entry)| entry.used)
            .map(|(path, _)| path.clone())
        else {
            return;
        };
        if let Some(entry) = cache.remove(&path) {
            held -= entry.kept.size();
        }
    }
}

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
    /// Sound effects by file, kept from their first play.
    cache: RefCell<HashMap<String, Entry>>,
    /// Counts the effects asked for, to tell which of the kept ones was asked for last.
    asked: Cell<u64>,
    /// The bytes the kept effects may take; `None` keeps [`SOUND_CACHE_LIMIT`] of them.
    budget: Cell<Option<usize>>,
    /// An effect that decodes to more bytes than this is not decoded ahead of playing.
    stream_over: Cell<Option<usize>>,
    /// Opens the long effects away from the thread that plays them.
    opener: Opener,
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
            stream_over: Cell::new(None),
            opener: Opener::default(),
            asked: Cell::new(0),
            budget: Cell::new(None),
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

    /// Decodes an effect that would take more than `bytes` once decoded as it plays, from its
    /// file's bytes, instead of whole before it starts; `None` (the default) decodes every one.
    pub fn set_stream_over(&mut self, bytes: Option<usize>) {
        self.stream_over.set(bytes);
    }

    /// Keeps effects while they take no more than `bytes`, dropping the one asked for longest
    /// ago first, instead of dropping all of them past [`SOUND_CACHE_LIMIT`] (the default,
    /// `None`). One that is playing stays, over the budget if need be, as does the one asked
    /// for last.
    pub fn set_budget(&mut self, bytes: Option<usize>) {
        self.budget.set(bytes);
    }

    /// How many sound effects are kept, decoded or as their file.
    pub fn cached_sounds(&self) -> usize {
        self.cache.borrow().len()
    }

    /// How many encoded music files are kept.
    pub fn cached_music(&self) -> usize {
        self.music_bytes.borrow().len()
    }

    /// The sound effect at `relative` ready to play, or `None` (reported once) when it is
    /// missing or not a format `rodio` decodes (MIDI included). A short one is decoded on first
    /// use only; a long one ([`Self::set_stream_over`]) decodes as it plays.
    pub fn effect(&self, relative: &str, fallback: &str) -> Option<EffectSource> {
        let candidates = self.files.candidates(relative, fallback);
        match self.kept(&candidates) {
            Some(Ok(sound)) => return Some(EffectSource::Decoded(PcmSource::new(&sound))),
            Some(Err(long)) => return Some(self.stream(&long)),
            None => {}
        }
        let (path, bytes) = self.read(relative, candidates)?;
        let bytes: SoundBytes = bytes.into();
        let long_over = |limit: Option<usize>, (channels, rate): (u16, u32)| {
            limit
                .filter(|limit| is_long(&bytes, channels, rate, *limit))
                .map(|_| Long::new(Arc::clone(&bytes), channels, rate))
        };
        // A long file that says its format in its headers is not opened here at all.
        let mut long = crate::audio_length::format(&bytes)
            .and_then(|format| long_over(self.stream_over.get(), format));
        if long.is_none() {
            let decoder = self.decoder(relative, Arc::clone(&bytes))?;
            let format = (decoder.channels().get(), decoder.sample_rate().get());
            long = long_over(self.stream_over.get(), format);
            if long.is_none() {
                let sound = decode_all(decoder);
                self.keep(path, Kept::Decoded(sound.clone()));
                return Some(EffectSource::Decoded(PcmSource::new(&sound)));
            }
        }
        let long = long?;
        self.keep(path, Kept::Long(long.clone()));
        Some(self.stream(&long))
    }

    /// Waits until every long effect played so far has been opened, so that its samples come
    /// without a pause: for a caller that reads them faster than they would play.
    pub fn wait_for_effects(&self) {
        self.opener.wait();
    }

    /// The sound effect at `relative` decoded to PCM whole, as [`Self::effect`] keeps a short
    /// one; a long one is decoded for the caller and not kept so.
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<DecodedSound> {
        let candidates = self.files.candidates(relative, fallback);
        let (path, bytes) = match self.kept(&candidates) {
            Some(Ok(sound)) => return Some(sound),
            Some(Err(long)) => return self.decoder(relative, long.bytes).map(decode_all),
            None => self.read(relative, candidates)?,
        };
        let sound = decode_all(self.decoder(relative, bytes.into())?);
        self.keep(path, Kept::Decoded(sound.clone()));
        Some(sound)
    }

    fn decoder(&self, relative: &str, bytes: SoundBytes) -> Option<Decoder<Cursor<SoundBytes>>> {
        open(bytes)
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()
    }

    fn stream(&self, long: &Long) -> EffectSource {
        EffectSource::Streamed(Box::new(self.opener.play(long)))
    }

    /// What is kept under one of `candidates`: its samples, or what a long one is played from.
    fn kept(&self, candidates: &[String]) -> Option<Result<DecodedSound, Long>> {
        let mut cache = self.cache.borrow_mut();
        let path = candidates.iter().find(|path| cache.contains_key(*path))?;
        let entry = cache.get_mut(path)?;
        entry.used = self.next_use();
        Some(match &entry.kept {
            Kept::Decoded(sound) => Ok(sound.clone()),
            Kept::Long(long) => Err(long.clone()),
        })
    }

    fn next_use(&self) -> u64 {
        self.asked.set(self.asked.get() + 1);
        self.asked.get()
    }

    fn keep(&self, path: String, kept: Kept) {
        let mut cache = self.cache.borrow_mut();
        if let Some(budget) = self.budget.get() {
            make_room(&mut cache, budget.saturating_sub(kept.size()));
        } else if cache.len() >= SOUND_CACHE_LIMIT {
            cache.clear();
        }
        let used = self.next_use();
        cache.insert(path, Entry { kept, used });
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
