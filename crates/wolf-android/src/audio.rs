// crates/wolf-android/src/audio.rs
//! Android audio through `rodio`: sound effects and looping
//! background music and sounds (Ogg, or MIDI through a SoundFont) read
//! through the game's [`GameFiles`], so APK assets and a sideloaded `Data`
//! folder play alike. Fades come from [`wolf_core::AudioMixer`] as sink
//! volumes. The sinks play into [`crate::out_stream`]'s output: a low-latency `AAudio` stream on
//! Android, `rodio`'s default stream where that does not open.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use rodio::source::ChannelVolume;
use rodio::{Decoder, Sink, Source};
use rustysynth::{MidiFile, MidiFileLoopType};
use wolf_core::audio_loop::{LoopedSamples, loop_region, loop_tags};
use wolf_core::{AudioEngine, BgmTrack, SoundEffect};
use wolf_host::GameFiles;
use wolf_host::files::{data_path, join};

use crate::midi::{MidiSource, SOUNDFONT_ENV, SoundFontLoader, SoundFontSource};
use crate::out_stream;

/// Sound effects kept in memory (decoded); the cache is emptied when it grows past this.
pub const SOUND_CACHE_LIMIT: usize = 64;

/// Encoded music files kept in memory; the cache is emptied when it grows past this. A track is
/// megabytes, where an effect is kilobytes, so far fewer are kept (a long session keeps 4 tracks,
/// 15 to 20 MB, not 64).
pub const BGM_CACHE_LIMIT: usize = 4;

/// Encoded file bytes, shared between plays.
type SoundBytes = Arc<[u8]>;

/// A sound effect decoded to PCM once, so each play only streams samples
/// (`Game.exe` preloads sounds into memory buffers too).
#[derive(Clone)]
pub struct DecodedSound {
    pub channels: u16,
    pub sample_rate: u32,
    /// Interleaved samples.
    pub samples: Arc<[f32]>,
}

/// Streams a [`DecodedSound`]'s shared samples without copying them.
#[derive(Clone)]
pub struct PcmSource {
    samples: Arc<[f32]>,
    pos: usize,
    channels: u16,
    sample_rate: u32,
}

impl PcmSource {
    pub fn new(sound: &DecodedSound) -> Self {
        Self {
            samples: Arc::clone(&sound.samples),
            pos: 0,
            channels: sound.channels,
            sample_rate: sound.sample_rate,
        }
    }
}

impl Iterator for PcmSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let sample = self.samples.get(self.pos).copied()?;
        self.pos += 1;
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.samples.len() - self.pos;
        (left, Some(left))
    }
}

impl Source for PcmSource {
    /// The format never changes, so the frame lasts until the sound ends.
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        let frames = self.samples.len() / usize::from(self.channels.max(1));
        Some(std::time::Duration::from_secs_f64(
            frames as f64 / f64::from(self.sample_rate.max(1)),
        ))
    }
}

/// A looping music track ready for a sink.
pub type BgmSource = Box<dyn Source<Item = f32> + Send>;

/// Music decoded whole and played once, then forever between the loop points
/// its file's own tags give ([`wolf_core::audio_loop`]).
pub struct TaggedLoop {
    samples: LoopedSamples,
    channels: u16,
    sample_rate: u32,
}

impl Iterator for TaggedLoop {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        self.samples.next()
    }
}

impl Source for TaggedLoop {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// It never ends.
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

impl TaggedLoop {
    /// `bytes` played to its end once, then looped over the region its
    /// `LOOPSTART` / `LOOPLENGTH` tags name. `None` when the file carries no
    /// loop tags, the tags name nothing inside the sound, or the file does not
    /// decode (the caller then loops the whole file).
    fn new(bytes: &SoundBytes) -> Option<Self> {
        let tags = loop_tags(bytes)?;
        let decoder = Decoder::new(Cursor::new(Arc::clone(bytes))).ok()?;
        let (channels, sample_rate) = (decoder.channels(), decoder.sample_rate());
        let samples: Arc<[f32]> = decoder.convert_samples().collect::<Vec<f32>>().into();
        let frames = samples.len() / usize::from(channels.max(1));
        let region = loop_region(&tags, sample_rate, frames)?;
        Some(Self {
            samples: LoopedSamples::new(samples, channels, region)?,
            channels,
            sample_rate,
        })
    }
}

/// Key of the warning given when MIDI music has no SoundFont.
const NO_SOUNDFONT: &str = "<no SoundFont>";

/// The sinks playing now.
#[derive(Default)]
struct Playing {
    bgm: RefCell<Option<Sink>>,
    /// One looping sink per BGS channel.
    bgs: RefCell<HashMap<i32, Sink>>,
    /// Sound effects still playing, with their channel, so a stop can reach
    /// them.
    sounds: RefCell<Vec<(i32, Sink)>>,
}

impl Playing {
    /// Pauses every sink, or lets them go on from where they stopped.
    fn set_paused(&self, paused: bool) {
        let set = |sink: &Sink| if paused { sink.pause() } else { sink.play() };
        self.bgm.borrow().iter().for_each(set);
        self.bgs.borrow().values().for_each(set);
        self.sounds.borrow().iter().for_each(|(_, sink)| set(sink));
    }

    /// Stops every sink on every channel and forgets them.
    fn stop_all(&self) {
        if let Some(sink) = self.bgm.borrow_mut().take() {
            sink.stop();
        }
        for (_, sink) in self.bgs.borrow_mut().drain() {
            sink.stop();
        }
        for (_, sink) in self.sounds.borrow_mut().drain(..) {
            sink.stop();
        }
    }
}

/// An open output device.
struct Output {
    /// Dropping the stream stops all audio, so it lives as long as the host.
    stream: out_stream::Output,
    playing: Rc<Playing>,
}

/// Pauses and resumes an [`AndroidAudio`] that the host owns: the activity
/// going to the background must not keep the speaker busy.
#[derive(Clone, Default)]
pub struct AudioControl {
    playing: Option<Rc<Playing>>,
    /// The output stream's figures and the way to ask for a new one.
    link: Option<out_stream::StreamLink>,
}

impl AudioControl {
    pub fn pause(&self) {
        if let Some(playing) = &self.playing {
            playing.set_paused(true);
        }
    }

    /// Plays on, and asks for a new output stream at once if the old one was lost while the app
    /// was away (earbuds put in or taken out): the supervisor would otherwise wait out its delay.
    pub fn resume(&self) {
        if let Some(playing) = &self.playing {
            playing.set_paused(false);
        }
        if let Some(link) = &self.link {
            link.wake();
        }
    }

    /// What the output stream reports of its timing and health, for the developer HUD; `None`
    /// for the default stream and for a run without a device.
    pub fn telemetry(&self) -> Option<wolf_render::AudioTelemetry> {
        self.link.as_ref().map(out_stream::StreamLink::telemetry)
    }
}

/// Plays audio on the default output device, or nothing when there is none
/// (headless runs, no permission): every call is then a no-op.
pub struct AndroidAudio {
    files: Option<Rc<dyn GameFiles>>,
    output: Option<Output>,
    /// Sound effects by file, decoded on first play.
    cache: RefCell<HashMap<String, DecodedSound>>,
    /// Encoded music files, which play looped from the bytes.
    music_bytes: RefCell<HashMap<String, SoundBytes>>,
    /// Synthesizes MIDI music; `None` skips it.
    soundfont: Option<SoundFontLoader>,
    /// Warnings already given (unplayable files by name), so each is given
    /// once.
    reported: RefCell<HashSet<String>>,
}

impl AndroidAudio {
    /// Opens the default output device; without one, logs a warning and
    /// stays silent. `files` are the game's files (`None`: the synthetic
    /// game, which has no audio). MIDI music uses `soundfont`
    /// ([`crate::midi::SoundFontPlan::find`] finds it), loaded when the first
    /// MIDI track plays.
    pub fn new(files: Option<Rc<dyn GameFiles>>, soundfont: Option<SoundFontSource>) -> Self {
        let output = match out_stream::open() {
            Ok(stream) => {
                log::info!("audio output: {:?}", stream.opened);
                Some(Output {
                    stream,
                    playing: Rc::default(),
                })
            }
            Err(error) => {
                log::warn!("no audio output ({error}); running silent");
                None
            }
        };
        let mut audio = Self::silent(files).with_soundfont(soundfont);
        audio.output = output;
        audio
    }

    /// Resolves and decodes files but never opens a device; MIDI is skipped
    /// until [`AndroidAudio::with_soundfont`] names a SoundFont.
    pub fn silent(files: Option<Rc<dyn GameFiles>>) -> Self {
        Self {
            files,
            output: None,
            cache: RefCell::new(HashMap::new()),
            music_bytes: RefCell::new(HashMap::new()),
            soundfont: None,
            reported: RefCell::new(HashSet::new()),
        }
    }

    /// Synthesizes MIDI with the SoundFont at `source` (read on first use).
    pub fn with_soundfont(mut self, source: Option<SoundFontSource>) -> Self {
        self.soundfont = source.map(SoundFontLoader::new);
        self
    }

    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// The handle that pauses and resumes this engine's sinks, usable after
    /// the engine moved into the host.
    pub fn control(&self) -> AudioControl {
        AudioControl {
            playing: self
                .output
                .as_ref()
                .map(|output| Rc::clone(&output.playing)),
            link: self.output.as_ref().and_then(|output| output.stream.link()),
        }
    }

    /// What the output stream reports of its timing and health, for the developer HUD.
    pub fn telemetry(&self) -> Option<wolf_render::AudioTelemetry> {
        self.output
            .as_ref()
            .and_then(|output| output.stream.telemetry())
    }

    /// The SoundFont MIDI music uses, if any.
    pub fn soundfont_source(&self) -> Option<&SoundFontSource> {
        self.soundfont.as_ref().map(SoundFontLoader::source)
    }

    /// The sound effect at `relative` decoded to PCM, or `None` (reported
    /// once) when it is missing or not a format `rodio` decodes (MIDI
    /// included). Decoded on first use only.
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<DecodedSound> {
        let candidates = candidates(relative, fallback);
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
        let (channels, sample_rate) = (decoder.channels(), decoder.sample_rate());
        let samples: Vec<f32> = decoder.convert_samples().collect();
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

    /// `bgm` as a looping source with its volume and pitch, or `None`
    /// (reported once) when it cannot play. MIDI without a SoundFont gives
    /// one warning for all tracks.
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
                    Ok(looped) => Box::new(looped.convert_samples()),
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

    /// A sink playing `bgm` looped on `output`, or `None` (reported).
    fn music_sink(&self, output: &Output, bgm: &BgmTrack) -> Option<Sink> {
        let source = self.bgm_source(bgm)?;
        // The source is queued before the mixer can poll the sink: see `Mixing::sink_with`.
        match output.stream.mixing.sink_with(source) {
            Ok(sink) => Some(sink),
            Err(error) => {
                self.report(&bgm.file, &error.to_string());
                None
            }
        }
    }

    /// The MIDI file at `relative` as a looping source. WOLF plays MIDI
    /// through `GuruGuruSMF4.dll` with its loop flag, and CC #111 marks the loop
    /// start, as in RPG Maker.
    fn midi(&self, relative: &str) -> Option<MidiSource> {
        let Some(loader) = &self.soundfont else {
            self.warn_once(
                NO_SOUNDFONT,
                &format!(
                    "no SoundFont found; MIDI music is skipped (set {} to a .sf2 file)",
                    SOUNDFONT_ENV
                ),
            );
            return None;
        };
        if loader.failed() {
            return None;
        }
        let midi = self.parse_midi(relative)?;
        Some(MidiSource::new(Arc::new(midi), loader.slot(), true))
    }

    /// The MIDI file at `relative`, with CC #111 as its loop start.
    fn parse_midi(&self, relative: &str) -> Option<MidiFile> {
        let bytes = self.bytes(relative, "BGM")?;
        MidiFile::new_with_loop_type(&mut Cursor::new(&bytes[..]), MidiFileLoopType::RpgMaker)
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()
    }

    /// Music file bytes, cached.
    fn bytes(&self, relative: &str, fallback: &str) -> Option<SoundBytes> {
        let candidates = candidates(relative, fallback);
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

    /// The first of `candidates` the game files have, with its path;
    /// `None` (reported once) when none does.
    fn read(&self, relative: &str, candidates: [String; 2]) -> Option<(String, Vec<u8>)> {
        let found = self.files.as_ref().and_then(|files| {
            candidates
                .into_iter()
                .find_map(|path| Some((path.clone(), files.read(&path)?)))
        });
        if found.is_none() {
            self.report(relative, "file not found");
        }
        // An Ogg file's comments that are not UTF-8 are made ASCII: the decoder refuses them.
        found.map(|(path, bytes)| (path, wolf_host::vorbis_comments::repaired(bytes)))
    }

    fn report(&self, file: &str, reason: &str) {
        self.warn_once(file, &format!("cannot play {file}: {reason}"));
    }

    fn warn_once(&self, key: &str, message: &str) {
        if self.reported.borrow_mut().insert(key.to_owned()) {
            log::warn!("{message}");
        }
    }
}

/// Dropping the engine silences it: the sinks stop at once instead of lingering in the mixer for
/// as long as anything still holds the output stream.
impl Drop for AndroidAudio {
    fn drop(&mut self) {
        if let Some(output) = &self.output {
            output.playing.stop_all();
            output.playing.set_paused(true);
        }
    }
}

impl AudioEngine for AndroidAudio {
    fn active_sounds(&self) -> usize {
        self.output.as_ref().map_or(0, |output| {
            output
                .playing
                .sounds
                .borrow()
                .iter()
                .filter(|(_, sink)| !sink.empty())
                .count()
        })
    }

    fn play_sound(&self, sound: &SoundEffect) {
        let Some(output) = &self.output else {
            return;
        };
        let Some(decoded) = self.decode(&sound.file, "SE") else {
            return;
        };
        let (left, right) = pan_gains(sound.pan);
        let source = PcmSource::new(&decoded)
            .amplify(sound.volume)
            .speed(sound.pitch);
        let panned = ChannelVolume::new(source, vec![left, right]);
        match output.stream.mixing.sink_with(panned) {
            Ok(sink) => {
                let mut sounds = output.playing.sounds.borrow_mut();
                sounds.retain(|(_, sink)| !sink.empty());
                sounds.push((sound.channel, sink));
            }
            Err(error) => self.report(&sound.file, &error.to_string()),
        }
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let Some(output) = &self.output else {
            return;
        };
        self.stop_bgm();
        *output.playing.bgm.borrow_mut() = self.music_sink(output, bgm);
    }

    fn set_bgm_level(&self, level: f32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgm.borrow().as_ref()
        {
            sink.set_volume(level);
        }
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        let Some(output) = &self.output else {
            return;
        };
        self.stop_bgs(channel);
        if let Some(sink) = self.music_sink(output, bgs) {
            output.playing.bgs.borrow_mut().insert(channel, sink);
        }
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgs.borrow().get(&channel)
        {
            sink.set_volume(level);
        }
    }

    fn stop_bgs(&self, channel: i32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgs.borrow_mut().remove(&channel)
        {
            sink.stop();
        }
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        if let Some(output) = &self.output {
            output
                .playing
                .sounds
                .borrow_mut()
                .retain(|(sound_channel, sink)| {
                    let stop = channel.is_none_or(|channel| channel == *sound_channel);
                    if stop {
                        sink.stop();
                    }
                    !stop && !sink.empty()
                });
        }
    }

    fn stop_bgm(&self) {
        if let Some(output) = &self.output
            && let Some(sink) = output.playing.bgm.borrow_mut().take()
        {
            sink.stop();
        }
    }
}

/// The paths a sound file may have: `Data/<relative>` (WOLF `\\` separators
/// allowed), else its file name inside `Data/<fallback>/`.
fn candidates(relative: &str, fallback: &str) -> [String; 2] {
    let normalized = data_path(relative);
    let file_name = normalized.rsplit('/').next().unwrap_or_default();
    let in_fallback = join(fallback, file_name);
    [normalized, in_fallback]
}

fn is_midi(file: &str) -> bool {
    Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi"))
}

/// Left and right gains for `pan` (`-1.0` left .. `1.0` right): the far
/// side fades out, the near side stays at full gain.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    ((1.0 - pan).min(1.0), (1.0 + pan).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::files::DirFiles;
    use pretty_assertions::assert_eq;
    use wolf_host::MemoryFiles;

    fn sample_data() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        if dir.is_dir() {
            Some(dir)
        } else {
            eprintln!("skipped: {} not found", dir.display());
            None
        }
    }

    fn sample_files() -> Option<Rc<dyn GameFiles>> {
        Some(Rc::new(DirFiles::new(&sample_data()?)))
    }

    fn sound(file: &str) -> SoundEffect {
        SoundEffect::from_percents(file.to_owned(), 100, 100, 0.0)
    }

    fn track(file: &str) -> BgmTrack {
        BgmTrack::from_percents(file.to_owned(), 100, 100)
    }

    fn memory(files: &[(&str, &[u8])]) -> Rc<dyn GameFiles> {
        let mut memory = MemoryFiles::new();
        for (path, bytes) in files {
            memory.insert(path, bytes.to_vec());
        }
        Rc::new(memory)
    }

    #[test]
    fn pans_by_fading_the_far_side() {
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 0.0));
        assert_eq!(pan_gains(0.5), (0.5, 1.0));
        assert_eq!(pan_gains(7.0), (0.0, 1.0));
    }

    #[test]
    fn no_files_and_no_device_is_silent_and_never_panics() {
        let audio = AndroidAudio::silent(None);
        assert!(!audio.has_output());
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.play_bgm(&track("BGM/Nope.ogg"));
        audio.set_bgm_level(0.5);
        audio.play_bgs(1, &track("BGS/Nope.ogg"));
        audio.set_bgs_level(1, 0.5);
        audio.stop_bgs(1);
        audio.stop_sounds(None);
        audio.stop_bgm();
        audio.control().pause();
        audio.control().resume();
        assert!(audio.decode("SE/Nope.ogg", "SE").is_none());
    }

    #[test]
    fn dropping_the_engine_stops_every_sink_and_empties_the_mixer_state() {
        let playing = Rc::new(Playing::default());
        let mut audio = AndroidAudio::silent(None);
        let Ok(stream) = out_stream::open() else {
            // Test runners have no sound card; the silent engine's drop is a no-op.
            drop(audio);
            return;
        };
        audio.output = Some(Output {
            stream,
            playing: Rc::clone(&playing),
        });
        drop(audio);
        assert!(playing.bgm.borrow().is_none());
        assert!(playing.bgs.borrow().is_empty());
        assert!(playing.sounds.borrow().is_empty());
    }

    #[test]
    fn dropping_a_silent_engine_is_harmless() {
        let audio = AndroidAudio::silent(None);
        let control = audio.control();
        drop(audio);
        control.pause();
        control.resume();
    }

    #[test]
    fn a_device_that_cannot_open_leaves_a_silent_engine() {
        // Test runners have no sound card; with one, the engine has output.
        let audio = AndroidAudio::new(None, None);
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.stop_bgm();
    }

    #[test]
    fn unplayable_files_are_reported_once() {
        let files = memory(&[("SE/bad.ogg", b"not vorbis"), ("BGM/Town.mid", b"MThd")]);
        let audio = AndroidAudio::silent(Some(files));
        for _ in 0..2 {
            assert!(audio.decode("SE/missing.ogg", "SE").is_none());
            assert!(audio.decode("SE/bad.ogg", "SE").is_none());
        }
        assert!(audio.decode("BGM/Town.mid", "BGM").is_none());
        let mut reported: Vec<String> = audio.reported.borrow().iter().cloned().collect();
        reported.sort();
        assert_eq!(reported, ["BGM/Town.mid", "SE/bad.ogg", "SE/missing.ogg"]);
    }

    #[test]
    fn midi_without_a_soundfont_warns_once_for_all_tracks() {
        let files = memory(&[("BGM/A.mid", &crate::midi::tests::one_note_midi())]);
        let audio = AndroidAudio::silent(Some(files));
        assert_eq!(audio.soundfont_source(), None);
        assert!(audio.bgm_source(&track("BGM/A.mid")).is_none());
        assert!(audio.bgm_source(&track("BGM/B.mid")).is_none());
        audio.play_bgm(&track("BGM/A.mid"));
        assert_eq!(
            audio.reported.borrow().iter().collect::<Vec<_>>(),
            [NO_SOUNDFONT]
        );
        // Ogg is unaffected: a missing file is its own warning.
        assert!(audio.bgm_source(&track("BGM/C.ogg")).is_none());
        assert_eq!(audio.reported.borrow().len(), 2);
    }

    #[test]
    fn midi_with_a_soundfont_becomes_a_stereo_source() {
        let files = memory(&[
            ("BGM/A.mid", &crate::midi::tests::one_note_midi()),
            ("BGM/Bad.mid", b"MThd"),
        ]);
        // The SoundFont is read in the background; a missing one only ends
        // the source once the load fails.
        let missing = SoundFontSource::File(PathBuf::from("/nonexistent/easywolf.sf2"));
        let audio = AndroidAudio::silent(Some(files)).with_soundfont(Some(missing.clone()));
        assert_eq!(audio.soundfont_source(), Some(&missing));
        let source = audio.bgm_source(&track("A.mid")).expect("MIDI source");
        assert_eq!((source.channels(), source.sample_rate()), (2, 44_100));
        // Bad SMF data is reported, checked through the parser: once the
        // missing SoundFont has failed to load, MIDI tracks skip parsing.
        assert!(audio.parse_midi("BGM/Bad.mid").is_none());
        assert!(audio.reported.borrow().contains("BGM/Bad.mid"));
    }

    #[test]
    fn files_resolve_relative_to_data_or_their_folder() {
        let files = memory(&[("SE/Get.ogg", b"a"), ("BGM/Town.mid", b"b")]);
        let audio = AndroidAudio::silent(Some(files));
        assert_eq!(audio.bytes("SE/Get.ogg", "SE").as_deref(), Some(&b"a"[..]));
        assert_eq!(audio.bytes(r"SE\Get.ogg", "SE").as_deref(), Some(&b"a"[..]));
        assert_eq!(audio.bytes("Get.ogg", "SE").as_deref(), Some(&b"a"[..]));
        assert_eq!(audio.bytes("Town.mid", "BGM").as_deref(), Some(&b"b"[..]));
        assert_eq!(audio.bytes("SE/Nope.ogg", "SE"), None);
    }

    #[test]
    fn bgm_cache_respects_four_track_limit() {
        // Four tracks of music, where sixty-four sounds are kept: music is megabytes a file.
        assert_eq!(BGM_CACHE_LIMIT, 4);
        assert_eq!(SOUND_CACHE_LIMIT, 64);
        let mut memory_files = MemoryFiles::new();
        for n in 0..=SOUND_CACHE_LIMIT {
            memory_files.insert(&format!("SE/{n}.ogg"), vec![0]);
            memory_files.insert(&format!("BGM/{n}.ogg"), vec![0]);
        }
        let audio = AndroidAudio::silent(Some(Rc::new(memory_files)));
        for n in 0..BGM_CACHE_LIMIT {
            audio.bytes(&format!("BGM/{n}.ogg"), "BGM").unwrap();
        }
        assert_eq!(audio.music_bytes.borrow().len(), 4);
        audio.bytes("BGM/4.ogg", "BGM").unwrap();
        assert_eq!(
            audio.music_bytes.borrow().len(),
            1,
            "the fifth track made room"
        );
        // Sound effects keep their own, larger, bound: a music track does not count in it.
        for n in 0..SOUND_CACHE_LIMIT {
            audio.decode(&format!("SE/{n}.ogg"), "SE");
        }
        assert_eq!(audio.music_bytes.borrow().len(), 1);
    }

    #[test]
    fn music_files_are_read_once_and_their_cache_is_bounded() {
        let mut memory_files = MemoryFiles::new();
        for n in 0..=BGM_CACHE_LIMIT {
            memory_files.insert(&format!("BGM/{n}.ogg"), vec![0]);
        }
        let audio = AndroidAudio::silent(Some(Rc::new(memory_files)));
        let first = audio.bytes("BGM/0.ogg", "BGM").unwrap();
        assert!(Arc::ptr_eq(
            &first,
            &audio.bytes("BGM/0.ogg", "BGM").unwrap()
        ));
        for n in 1..BGM_CACHE_LIMIT {
            audio.bytes(&format!("BGM/{n}.ogg"), "BGM").unwrap();
        }
        assert_eq!(audio.music_bytes.borrow().len(), BGM_CACHE_LIMIT);
        // One more than the limit empties the cache before inserting.
        audio
            .bytes(&format!("BGM/{BGM_CACHE_LIMIT}.ogg"), "BGM")
            .unwrap();
        assert_eq!(audio.music_bytes.borrow().len(), 1);
    }

    /// A 16-bit PCM WAV file of `samples` (interleaved).
    fn wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_len = u32::try_from(samples.len() * 2).unwrap();
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + data_len).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(channels.to_le_bytes());
        bytes.extend(sample_rate.to_le_bytes());
        bytes.extend((sample_rate * u32::from(channels) * 2).to_le_bytes());
        bytes.extend((channels * 2).to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data_len.to_le_bytes());
        bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        bytes
    }

    /// Counts the reads that reach the wrapped files.
    #[derive(Debug)]
    struct CountingFiles {
        files: MemoryFiles,
        reads: std::cell::Cell<usize>,
    }

    impl GameFiles for CountingFiles {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.reads.set(self.reads.get() + 1);
            self.files.read(path)
        }

        fn list(&self, dir: &str) -> Vec<String> {
            self.files.list(dir)
        }
    }

    #[test]
    fn pcm_source_streams_the_shared_samples_in_their_format() {
        let sound = DecodedSound {
            channels: 2,
            sample_rate: 22_050,
            samples: Arc::from(vec![0.5, -0.5, 0.25, -0.25]),
        };
        let source = PcmSource::new(&sound);
        assert_eq!((source.channels(), source.sample_rate()), (2, 22_050));
        assert_eq!(
            source.total_duration(),
            Some(std::time::Duration::from_secs_f64(2.0 / 22_050.0))
        );
        assert_eq!(Arc::strong_count(&sound.samples), 2, "shares the buffer");
        assert_eq!(source.collect::<Vec<_>>(), [0.5, -0.5, 0.25, -0.25]);
        assert_eq!(Arc::strong_count(&sound.samples), 1);
    }

    #[test]
    fn sounds_decode_once_and_keep_their_format() {
        let mut files = MemoryFiles::new();
        files.insert("SE/Beep.wav", wav(2, 22_050, &[0, 16_384, -16_384, 32_767]));
        let files = Rc::new(CountingFiles {
            files,
            reads: std::cell::Cell::new(0),
        });
        let audio = AndroidAudio::silent(Some(files.clone()));

        let first = audio.decode("SE/Beep.wav", "SE").expect("decodes");
        assert_eq!((first.channels, first.sample_rate), (2, 22_050));
        assert_eq!(first.samples.len(), 4);
        assert!((first.samples[1] - 0.5).abs() < 1e-3);

        let reads = files.reads.get();
        assert!(reads > 0);
        let second = audio.decode("SE/Beep.wav", "SE").expect("cache hit");
        assert_eq!(files.reads.get(), reads, "a hit reads nothing");
        assert!(Arc::ptr_eq(&first.samples, &second.samples));
        // Found by file name in the fallback folder, it is the same entry.
        let third = audio.decode("Beep.wav", "SE").expect("cache hit");
        assert!(Arc::ptr_eq(&first.samples, &third.samples));
        assert_eq!(audio.cache.borrow().len(), 1);
    }

    #[test]
    fn the_decoded_sound_cache_is_bounded() {
        let mut files = MemoryFiles::new();
        for n in 0..=SOUND_CACHE_LIMIT {
            files.insert(&format!("SE/{n}.wav"), wav(1, 8_000, &[0, 1]));
        }
        let audio = AndroidAudio::silent(Some(Rc::new(files)));
        for n in 0..SOUND_CACHE_LIMIT {
            audio.decode(&format!("SE/{n}.wav"), "SE").unwrap();
        }
        assert_eq!(audio.cache.borrow().len(), SOUND_CACHE_LIMIT);
        // One more than the limit empties the cache before inserting.
        audio
            .decode(&format!("SE/{SOUND_CACHE_LIMIT}.wav"), "SE")
            .unwrap();
        assert_eq!(audio.cache.borrow().len(), 1);
    }

    #[test]
    fn sample_game_sound_effects_decode_from_the_game_files() {
        let Some(files) = sample_files() else {
            return;
        };
        let audio = AndroidAudio::silent(Some(files));
        for file in [
            "SE/System_Get2_wolf.ogg",
            "SE/Effect_Bomb1_panop.ogg",
            "SystemFile/SE_Enter.ogg",
            "SystemFile/SE_Cursor.ogg",
        ] {
            let sound = audio.decode(file, "SE").unwrap_or_else(|| panic!("{file}"));
            assert!(sound.sample_rate > 0 && sound.channels > 0, "{file}");
            assert!(!sound.samples.is_empty(), "{file} has samples");
        }
        // Decoded twice, decoded once: the second comes from the cache.
        audio.decode("SE/System_Get2_wolf.ogg", "SE").unwrap();
        assert_eq!(audio.cache.borrow().len(), 4);
    }

    /// A silent MPEG-1 Layer III file of `frames` frames (stereo, 44.1 kHz),
    /// behind an `ID3v2` tag holding `text`.
    fn silent_mp3(text: &str, frames: usize) -> Vec<u8> {
        let mut body = b"TXXX\0\0\0\x20\0\0\0".to_vec();
        body.extend_from_slice(text.as_bytes());
        let size = body.len();
        let mut bytes = b"ID3\x03\0\0".to_vec();
        bytes.extend_from_slice(&[
            0,
            0,
            u8::try_from(size >> 7 & 0x7f).unwrap(),
            u8::try_from(size & 0x7f).unwrap(),
        ]);
        bytes.extend_from_slice(&body);
        for _ in 0..frames {
            bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            bytes.extend_from_slice(&[0; 413]);
        }
        bytes
    }

    #[test]
    fn music_with_loop_tags_loops_between_them() {
        let file: SoundBytes = silent_mp3("LOOPSTART=100", 40).into();
        let mut tagged = TaggedLoop::new(&file).expect("tagged loop");
        assert_eq!((tagged.channels(), tagged.sample_rate()), (2, 44_100));
        assert_eq!(tagged.total_duration(), None, "endless");
        // Well past the 40 frames of the file: the loop wraps.
        let played = 40 * 1152 * 2 * 3;
        assert_eq!(tagged.by_ref().take(played).count(), played);
    }

    #[test]
    fn music_without_usable_loop_tags_is_not_tagged() {
        // No tag, a tag of 0 (no loop start) and a start past the end.
        for text in ["TIT2 Field", "LOOPSTART=0", "LOOPSTART=900000"] {
            let file: SoundBytes = silent_mp3(text, 40).into();
            assert!(TaggedLoop::new(&file).is_none(), "{text}");
        }
        let wav: SoundBytes = wav(1, 8000, &[0; 64]).into();
        assert!(TaggedLoop::new(&wav).is_none(), "not Ogg or MP3");
    }

    #[test]
    fn ogg_bgm_loops_with_volume_and_pitch() {
        let Some(files) = sample_files() else {
            return;
        };
        let audio = AndroidAudio::silent(Some(files));
        let source = audio
            .bgm_source(&BgmTrack::from_percents(
                "SE/System_Get2_wolf.ogg".to_owned(),
                50,
                200,
            ))
            .expect("Ogg source");
        assert_eq!(source.total_duration(), None, "looped");
        assert!(source.take(44_100 * 2 * 5).count() == 44_100 * 2 * 5);
    }

    #[test]
    fn sample_game_midi_tracks_parse() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = AndroidAudio::silent(sample_files());
        let mut tracks = 0;
        for entry in std::fs::read_dir(dir.join("BGM")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if is_midi(&name) {
                assert!(audio.parse_midi(&format!("BGM/{name}")).is_some(), "{name}");
                tracks += 1;
            }
        }
        assert_eq!(tracks, 72);
        assert!(audio.reported.borrow().is_empty());
    }

    #[test]
    fn pausing_stops_every_sink_and_resuming_restarts_them() {
        let (sink, _queue) = Sink::new_idle();
        let (loop_sink, _loop_queue) = Sink::new_idle();
        let (sound_sink, _sound_queue) = Sink::new_idle();
        let playing = Playing::default();
        *playing.bgm.borrow_mut() = Some(sink);
        playing.bgs.borrow_mut().insert(1, loop_sink);
        playing.sounds.borrow_mut().push((0, sound_sink));
        let paused = |playing: &Playing| {
            (
                playing.bgm.borrow().as_ref().unwrap().is_paused(),
                playing.bgs.borrow()[&1].is_paused(),
                playing.sounds.borrow()[0].1.is_paused(),
            )
        };
        assert_eq!(paused(&playing), (false, false, false));
        playing.set_paused(true);
        assert_eq!(paused(&playing), (true, true, true));
        playing.set_paused(false);
        assert_eq!(paused(&playing), (false, false, false));
    }
}
