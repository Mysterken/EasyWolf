//! Desktop audio through `rodio`: sound effects and looping background
//! music and sounds (Ogg, or MIDI through a SoundFont) from the game's
//! `Data` directory. Fades come from [`wolf_core::AudioMixer`] as sink
//! volumes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rodio::dynamic_mixer::{DynamicMixer, DynamicMixerController, mixer};
use rodio::source::ChannelVolume;
use rodio::{Decoder, OutputStream, OutputStreamHandle, PlayError, Sink, Source};
use rustysynth::{MidiFile, MidiFileLoopType};
use wolf_core::audio_loop::{LoopedSamples, loop_region, loop_tags};
use wolf_core::{AudioEngine, BgmTrack, SoundEffect};
use wolf_host::{GameFiles, resolve_ignoring_case};

use crate::midi::{MidiSource, SoundFontLoader, SoundFontSource, find_soundfont};

/// Files kept in memory (decoded sound effects, encoded music); each cache
/// is emptied when it grows past this.
pub const SOUND_CACHE_LIMIT: usize = 64;

/// How many encoded music files stay in memory: the track playing, the one before it that a
/// scene change returns to, and room for a battle theme and a jingle. A track is megabytes, so
/// the cache is kept short (the sound effects, which are small, have [`SOUND_CACHE_LIMIT`]).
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

/// The buffer sizes, in frames, tried for the output stream, in order: about
/// 21, 11 and 43 ms at 48 kHz. Smaller ones starve when a frame is late and
/// ALSA reports an underrun; the devices' defaults (2048 to 8192 frames)
/// delay a menu sound by 50 to 200 ms.
const LOW_LATENCY_FRAMES: [u32; 3] = [1024, 512, 2048];

/// The variable that names a buffer size, in frames, to try first.
const BUFFER_VARIABLE: &str = "EASYWOLF_AUDIO_BUFFER";

/// The sample rate and channel count the low-latency stream asks for when
/// the device names no default.
const STEREO: u16 = 2;

/// What a low-latency stream was opened with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StreamFacts {
    sample_rate: u32,
    buffer_frames: u32,
}

/// A handle on what the output stream reports, which the app reads once per frame for the
/// developer HUD while the host owns the audio engine itself.
#[derive(Debug, Clone)]
pub struct AudioProbe {
    opened: StreamFacts,
    errors: Arc<AtomicU32>,
}

impl AudioProbe {
    /// The stream's figures as of now.
    pub fn telemetry(&self) -> wolf_render::AudioTelemetry {
        self.opened.telemetry(self.errors.load(Ordering::Relaxed))
    }
}

impl StreamFacts {
    /// The figures the developer HUD shows: the buffer's length is the delay of a sound (the
    /// device's own latency is not reported through this stream), and the errors it has reported.
    fn telemetry(self, errors: u32) -> wolf_render::AudioTelemetry {
        let buffer_ms = if self.sample_rate == 0 {
            0.0
        } else {
            self.buffer_frames as f32 * 1000.0 / self.sample_rate as f32
        };
        wolf_render::AudioTelemetry {
            latency_ms: buffer_ms,
            buffer_ms,
            sample_rate: self.sample_rate,
            burst_frames: self.buffer_frames,
            buffer_frames: self.buffer_frames,
            low_latency: true,
            xruns: errors,
            reopens: 0,
        }
    }
}

/// How sinks reach the output device.
enum Backend {
    /// A stream opened here with a small fixed buffer ([`open_low_latency`]).
    LowLatency {
        /// Dropping the stream stops all audio, so it lives as long as the host.
        _stream: cpal::Stream,
        mixer: Arc<DynamicMixerController<f32>>,
        /// What the stream was opened with, for the developer HUD.
        opened: StreamFacts,
        /// Errors the stream has reported (underruns among them), counted by its callback.
        errors: Arc<AtomicU32>,
    },
    /// rodio's default stream, with the device's own buffer size.
    Default {
        _stream: OutputStream,
        handle: OutputStreamHandle,
    },
}

impl Backend {
    /// Opens the low-latency stream on the default device, else rodio's
    /// default one.
    fn open() -> Result<Self, rodio::StreamError> {
        if let Some(backend) = open_low_latency() {
            return Ok(backend);
        }
        let (stream, handle) = OutputStream::try_default()?;
        Ok(Self::Default {
            _stream: stream,
            handle,
        })
    }

    /// `source` playing on the device without a sink: sound effects, which
    /// need only be stopped.
    ///
    /// # Errors
    ///
    /// The device is gone ([`PlayError::NoDevice`]).
    fn play_direct<S>(&self, source: S) -> Result<SoundHandle, PlayError>
    where
        S: Source<Item = f32> + Send + 'static,
    {
        match self {
            Self::LowLatency { mixer, .. } => Ok(play_direct_on_mixer(mixer, source)),
            Self::Default { handle, .. } => {
                let state = Arc::new(SoundState::default());
                handle.play_raw(Tracked {
                    inner: source,
                    state: Arc::clone(&state),
                })?;
                Ok(SoundHandle(state))
            }
        }
    }

    /// A new sink playing `source` on the device.
    ///
    /// The source is queued before the sink joins the mixer: a sink that
    /// joins empty first plays rodio's keep-alive silence (512 samples, about
    /// 10 ms) before the sound, in the silence's own format, as
    /// [`Sink::try_new`] then `append` does.
    ///
    /// # Errors
    ///
    /// The device is gone ([`PlayError::NoDevice`]).
    fn play<S>(&self, source: S) -> Result<Sink, PlayError>
    where
        S: Source<Item = f32> + Send + 'static,
    {
        match self {
            Self::LowLatency { mixer, .. } => Ok(play_on_mixer(mixer, source)),
            Self::Default { handle, .. } => {
                let (sink, queue) = Sink::new_idle();
                sink.append(source);
                handle.play_raw(queue)?;
                Ok(sink)
            }
        }
    }
}

/// Whether a sound effect playing straight on the mixer is still going, and
/// the request to cut it short.
#[derive(Default)]
struct SoundState {
    stopped: AtomicBool,
    finished: AtomicBool,
}

/// A handle on a sound effect played by [`Backend::play_direct`]: all a
/// sink offered the effects, at the price of one shared allocation.
#[derive(Clone)]
struct SoundHandle(Arc<SoundState>);

impl SoundHandle {
    fn is_playing(&self) -> bool {
        !self.0.finished.load(Ordering::Relaxed)
    }

    /// Ends the sound at its next sample.
    fn stop(&self) {
        self.0.stopped.store(true, Ordering::Relaxed);
    }
}

/// A source that ends when its [`SoundHandle`] stops it, and reports when
/// it is over (by its end, a stop, or the mixer dropping it).
struct Tracked<S> {
    inner: S,
    state: Arc<SoundState>,
}

impl<S: Source<Item = f32>> Iterator for Tracked<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.state.stopped.load(Ordering::Relaxed) {
            return None;
        }
        self.inner.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S: Source<Item = f32>> Source for Tracked<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }
}

impl<S> Drop for Tracked<S> {
    fn drop(&mut self) {
        self.state.finished.store(true, Ordering::Relaxed);
    }
}

/// `source` playing on `mixer`, joined with the format it has from its first
/// sample: no sink, so no queue to start up, no silence ahead of the sound
/// and nothing to build but one shared flag pair.
fn play_direct_on_mixer<S>(mixer: &DynamicMixerController<f32>, source: S) -> SoundHandle
where
    S: Source<Item = f32> + Send + 'static,
{
    let state = Arc::new(SoundState::default());
    mixer.add(Tracked {
        inner: source,
        state: Arc::clone(&state),
    });
    SoundHandle(state)
}

/// A new sink playing `source` on `mixer`, queued before it joins.
fn play_on_mixer<S>(mixer: &DynamicMixerController<f32>, source: S) -> Sink
where
    S: Source<Item = f32> + Send + 'static,
{
    let (sink, queue) = Sink::new_idle();
    sink.append(source);
    mixer.add(queue);
    sink
}

/// The buffer size `value`, the content of [`BUFFER_VARIABLE`], asks for.
fn requested_buffer(value: Option<&str>) -> Option<u32> {
    value?.trim().parse().ok().filter(|&frames| frames > 0)
}

/// The buffer sizes to try, in order: `requested` first, then those of
/// [`LOW_LATENCY_FRAMES`]; of these, those within the range the device names,
/// all of them when it names none.
fn low_latency_buffers(supported: &cpal::SupportedBufferSize, requested: Option<u32>) -> Vec<u32> {
    requested
        .into_iter()
        .chain(LOW_LATENCY_FRAMES)
        .filter(|frames| match supported {
            cpal::SupportedBufferSize::Range { min, max } => (*min..=*max).contains(frames),
            cpal::SupportedBufferSize::Unknown => true,
        })
        .fold(Vec::new(), |mut sizes, frames| {
            if !sizes.contains(&frames) {
                sizes.push(frames);
            }
            sizes
        })
}

/// Opens the default output device with a small fixed buffer: stereo at the
/// device's sample rate, the first of [`low_latency_buffers`] it takes.
/// `None` when there is no device, it names no usable format, or it refuses
/// every size; the caller then falls back to a default stream.
fn open_low_latency() -> Option<Backend> {
    let device = cpal::default_host().default_output_device()?;
    let default = device.default_output_config().ok()?;
    let sample_rate = default.sample_rate();
    let supported = device
        .supported_output_configs()
        .ok()?
        .find(|range| {
            range.channels() == STEREO
                && range.sample_format() == default.sample_format()
                && (range.min_sample_rate()..=range.max_sample_rate()).contains(&sample_rate)
        })?
        .with_sample_rate(sample_rate);
    let requested = requested_buffer(std::env::var(BUFFER_VARIABLE).ok().as_deref());
    for frames in low_latency_buffers(supported.buffer_size(), requested) {
        let config = cpal::StreamConfig {
            channels: STEREO,
            sample_rate,
            buffer_size: cpal::BufferSize::Fixed(frames),
        };
        let (controller, source) = mixer::<f32>(STEREO, sample_rate.0);
        let errors = Arc::new(AtomicU32::new(0));
        match build_stream(
            &device,
            &config,
            supported.sample_format(),
            source,
            Arc::clone(&errors),
        ) {
            Ok(stream) if stream.play().is_ok() => {
                log::info!("audio: {frames}-frame buffer at {} Hz", sample_rate.0);
                return Some(Backend::LowLatency {
                    _stream: stream,
                    mixer: controller,
                    opened: StreamFacts {
                        sample_rate: sample_rate.0,
                        buffer_frames: frames,
                    },
                    errors,
                });
            }
            Ok(_) => {}
            Err(error) => log::debug!("audio: a {frames}-frame buffer is refused: {error}"),
        }
    }
    log::info!("audio: no small buffer accepted; using the default stream");
    None
}

/// An output stream on `device` that plays `source`, converted to the
/// device's sample format (the common ones; another is refused).
fn build_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: cpal::SampleFormat,
    source: DynamicMixer<f32>,
    errors: Arc<AtomicU32>,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    match format {
        cpal::SampleFormat::F32 => stream_of::<f32>(device, config, source, errors),
        cpal::SampleFormat::I16 => stream_of::<i16>(device, config, source, errors),
        cpal::SampleFormat::U16 => stream_of::<u16>(device, config, source, errors),
        _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
    }
}

fn stream_of<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut source: DynamicMixer<f32>,
    errors: Arc<AtomicU32>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            for out in data {
                // Silence when no sound is playing.
                *out = T::from_sample(source.next().unwrap_or(0.0));
            }
        },
        move |error| {
            errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("an error occurred on the audio output stream: {error}");
        },
        None,
    )
}

/// An open output device.
struct Output {
    backend: Backend,
    bgm: RefCell<Option<Sink>>,
    /// One looping sink per BGS channel.
    bgs: RefCell<HashMap<i32, Sink>>,
    /// Sound effects still playing, with their channel, so a stop can
    /// reach them.
    sounds: RefCell<Vec<(i32, SoundHandle)>>,
}

/// Plays audio on the default output device, or nothing when there is none
/// (headless machines, containers): every call is then a no-op.
pub struct DesktopAudio {
    data_dir: Option<PathBuf>,
    /// The game's files when they are not on disk (a sideloaded archive);
    /// they are then read from here, and `data_dir` only places the SoundFont.
    files: Option<Rc<dyn GameFiles>>,
    output: Option<Output>,
    /// Sound effects by file, decoded on first play.
    cache: RefCell<HashMap<PathBuf, DecodedSound>>,
    /// Encoded music files, which play looped from the bytes.
    music_bytes: RefCell<HashMap<PathBuf, SoundBytes>>,
    /// Synthesizes MIDI music; `None` skips it (only a [`DesktopAudio::silent`]
    /// player without [`DesktopAudio::with_soundfont`]).
    soundfont: Option<SoundFontLoader>,
    /// Warnings already given (unplayable files by name), so each is given
    /// once.
    reported: RefCell<HashSet<String>>,
    /// Unplayable files not yet taken by [`AudioEngine::take_errors`].
    errors: RefCell<Vec<String>>,
}

impl DesktopAudio {
    /// Opens the default output device; without one, logs a warning and
    /// stays silent. MIDI music uses the SoundFont [`find_soundfont`] finds
    /// (the built-in one when there is no other), loaded when the first MIDI
    /// track plays.
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let soundfont = find_soundfont(data_dir.as_deref());
        let output = match Backend::open() {
            Ok(backend) => Some(Output {
                backend,
                bgm: RefCell::new(None),
                bgs: RefCell::new(HashMap::new()),
                sounds: RefCell::new(Vec::new()),
            }),
            Err(error) => {
                eprintln!("warning: no audio output ({error}); running silent");
                None
            }
        };
        Self {
            output,
            ..Self::silent(data_dir).with_soundfont(Some(soundfont))
        }
    }

    /// A handle on what the output stream reports of its timing and health, for the developer
    /// HUD, that stays valid after the audio engine has moved into the host; `None` when rodio's
    /// default stream plays (it reports nothing) or there is no device.
    pub fn probe(&self) -> Option<AudioProbe> {
        match &self.output.as_ref()?.backend {
            Backend::LowLatency { opened, errors, .. } => Some(AudioProbe {
                opened: *opened,
                errors: Arc::clone(errors),
            }),
            Backend::Default { .. } => None,
        }
    }

    /// Resolves and decodes files but never opens a device; MIDI is skipped
    /// until [`DesktopAudio::with_soundfont`] names a SoundFont.
    pub fn silent(data_dir: Option<PathBuf>) -> Self {
        Self {
            data_dir,
            files: None,
            output: None,
            cache: RefCell::new(HashMap::new()),
            music_bytes: RefCell::new(HashMap::new()),
            soundfont: None,
            reported: RefCell::new(HashSet::new()),
            errors: RefCell::new(Vec::new()),
        }
    }

    /// Reads the sounds from `files` instead of the disk, for a game held in
    /// memory.
    pub fn with_files(self, files: Rc<dyn GameFiles>) -> Self {
        Self {
            files: Some(files),
            ..self
        }
    }

    /// Synthesizes MIDI with the SoundFont from `source` (read on first use).
    pub fn with_soundfont(self, source: Option<SoundFontSource>) -> Self {
        Self {
            soundfont: source.map(SoundFontLoader::new),
            ..self
        }
    }

    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// The SoundFont MIDI music uses, if any.
    pub fn soundfont_source(&self) -> Option<&SoundFontSource> {
        self.soundfont.as_ref().map(SoundFontLoader::source)
    }

    /// The file `relative` names: `Data/<relative>` (WOLF `\\` separators
    /// allowed), else its file name inside `Data/<fallback>/`. Each is
    /// tried as spelled, then ignoring case: the game's paths come from a
    /// case-insensitive Windows disk.
    pub fn resolve(&self, relative: &str, fallback: &str) -> Option<PathBuf> {
        let normalized = relative.replace('\\', "/");
        let file_name = Path::new(&normalized).file_name()?.to_str()?;
        let in_fallback = format!("{fallback}/{file_name}");
        if let Some(files) = &self.files {
            return [normalized, in_fallback]
                .into_iter()
                .find_map(|path| listed_ignoring_case(files.as_ref(), &path))
                .map(PathBuf::from);
        }
        let dir = self.data_dir.as_deref()?;
        [normalized.as_str(), in_fallback.as_str()]
            .into_iter()
            .map(|path| dir.join(path))
            .find(|path| path.is_file())
            .or_else(|| {
                [normalized.as_str(), in_fallback.as_str()]
                    .into_iter()
                    .filter_map(|path| resolve_ignoring_case(dir, path))
                    .find(|path| path.is_file())
            })
    }

    /// The sound effect at `relative` decoded to PCM, or `None` (reported
    /// once) when it is missing or not a format `rodio` decodes (MIDI
    /// included). Decoded on first use only.
    pub fn decode(&self, relative: &str, fallback: &str) -> Option<DecodedSound> {
        let Some(path) = self.resolve(relative, fallback) else {
            self.report(relative, "file not found");
            return None;
        };
        if let Some(sound) = self.cache.borrow().get(&path) {
            return Some(sound.clone());
        }
        let bytes = self
            .read(&path)
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()?;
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
        output
            .backend
            .play(source)
            .map_err(|error| self.report(&bgm.file, &error.to_string()))
            .ok()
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
                    crate::midi::SOUNDFONT_ENV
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
        let Some(path) = self.resolve(relative, fallback) else {
            self.report(relative, "file not found");
            return None;
        };
        if let Some(bytes) = self.music_bytes.borrow().get(&path) {
            return Some(Arc::clone(bytes));
        }
        let bytes: SoundBytes = self
            .read(&path)
            .map_err(|error| self.report(relative, &error.to_string()))
            .ok()?
            .into();
        let mut cache = self.music_bytes.borrow_mut();
        if cache.len() >= BGM_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(path, Arc::clone(&bytes));
        Some(bytes)
    }

    /// The bytes of the file [`Self::resolve`] found at `path`, an Ogg file's
    /// comments that are not UTF-8 made ASCII (the decoder refuses them).
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        let bytes = match &self.files {
            None => std::fs::read(path)?,
            Some(files) => path
                .to_str()
                .and_then(|path| files.read(path))
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?,
        };
        Ok(wolf_host::vorbis_comments::repaired(bytes))
    }

    /// Queues the file as unplayable, once; the host warns of it and records
    /// the fault ([`AudioEngine::take_errors`]).
    fn report(&self, file: &str, reason: &str) {
        if self.reported.borrow_mut().insert(file.to_owned()) {
            self.errors
                .borrow_mut()
                .push(format!("cannot play {file}: {reason}"));
        }
    }

    fn warn_once(&self, key: &str, message: &str) {
        if self.reported.borrow_mut().insert(key.to_owned()) {
            eprintln!("warning: {message}");
        }
    }
}

impl AudioEngine for DesktopAudio {
    fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut *self.errors.borrow_mut())
    }

    fn active_sounds(&self) -> usize {
        self.output.as_ref().map_or(0, |output| {
            output
                .sounds
                .borrow()
                .iter()
                .filter(|(_, sound)| sound.is_playing())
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
        match output.backend.play_direct(panned) {
            Ok(handle) => {
                let mut sounds = output.sounds.borrow_mut();
                sounds.retain(|(_, sound)| sound.is_playing());
                sounds.push((sound.channel, handle));
            }
            Err(error) => self.report(&sound.file, &error.to_string()),
        }
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let Some(output) = &self.output else {
            return;
        };
        self.stop_bgm();
        *output.bgm.borrow_mut() = self.music_sink(output, bgm);
    }

    fn set_bgm_level(&self, level: f32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.bgm.borrow().as_ref()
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
            output.bgs.borrow_mut().insert(channel, sink);
        }
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.bgs.borrow().get(&channel)
        {
            sink.set_volume(level);
        }
    }

    fn stop_bgs(&self, channel: i32) {
        if let Some(output) = &self.output
            && let Some(sink) = output.bgs.borrow_mut().remove(&channel)
        {
            sink.stop();
        }
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        if let Some(output) = &self.output {
            output.sounds.borrow_mut().retain(|(sound_channel, sound)| {
                let stop = channel.is_none_or(|channel| channel == *sound_channel);
                if stop {
                    sound.stop();
                }
                !stop && sound.is_playing()
            });
        }
    }

    fn stop_bgm(&self) {
        if let Some(output) = &self.output
            && let Some(sink) = output.bgm.borrow_mut().take()
        {
            sink.stop();
        }
    }
}

/// The path `files` lists for `path`, ignoring case: the game's paths come
/// from a case-insensitive Windows disk, an archive's from whoever packed it.
fn listed_ignoring_case(files: &dyn GameFiles, path: &str) -> Option<String> {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    files
        .list(dir)
        .into_iter()
        .find(|listed| listed.eq_ignore_ascii_case(path))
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
pub(crate) mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn sample_data() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        if dir.is_dir() {
            Some(dir)
        } else {
            eprintln!("skipped: {} not found", dir.display());
            None
        }
    }

    /// The Ogg CRC of one page, bit by bit.
    fn ogg_crc(page: &[u8]) -> u32 {
        let mut crc = 0u32;
        for (i, &byte) in page.iter().enumerate() {
            let byte = if (22..26).contains(&i) { 0 } else { byte };
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    /// The size of the Ogg page at `at`.
    fn ogg_page_len(bytes: &[u8], at: usize) -> usize {
        let segments = usize::from(bytes[at + 26]);
        27 + segments
            + bytes[at + 27..at + 27 + segments]
                .iter()
                .map(|&n| usize::from(n))
                .sum::<usize>()
    }

    #[test]
    fn an_ogg_file_with_a_shift_jis_vendor_string_plays_once_repaired() {
        // A game's music file: the vendor string of the comment header
        // (the second page) is not UTF-8, which the decoder refuses.
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game_v3733_ja/Data/SystemFile/SE_Cursor.ogg");
        let Ok(mut bytes) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        assert!(Decoder::new(Cursor::new(bytes.clone())).is_ok());
        let second = ogg_page_len(&bytes, 0);
        let vendor = second + 27 + usize::from(bytes[second + 26]) + 7 + 4;
        bytes[vendor] = 0x83;
        let end = second + ogg_page_len(&bytes, second);
        let crc = ogg_crc(&bytes[second..end]);
        bytes[second + 22..second + 26].copy_from_slice(&crc.to_le_bytes());
        assert!(
            Decoder::new(Cursor::new(bytes.clone())).is_err(),
            "the damaged file must be refused for the repair to mean anything"
        );
        let repaired = wolf_host::vorbis_comments::repaired(bytes);
        assert!(Decoder::new(Cursor::new(repaired)).is_ok());
    }

    fn sound(file: &str) -> SoundEffect {
        SoundEffect::from_percents(file.to_owned(), 100, 100, 0.0)
    }

    #[test]
    fn sounds_of_a_game_in_memory_are_found_ignoring_case_and_decoded() {
        let mut memory = wolf_host::MemoryFiles::new();
        memory.insert("SE/Step.WAV", wav(1, 8000, &[0, 1000, -1000, 0]));
        memory.insert("BGM/theme.wav", wav(1, 8000, &[0; 8]));
        let audio = DesktopAudio::silent(None).with_files(wolf_host::open_memory_files(memory));
        for (relative, fallback, found) in [
            ("SE/step.wav", "SE", "SE/Step.WAV"),
            (r"SE\STEP.wav", "SE", "SE/Step.WAV"),
            ("step.wav", "SE", "SE/Step.WAV"),
            ("BGM/THEME.wav", "BGM", "BGM/theme.wav"),
        ] {
            assert_eq!(
                audio.resolve(relative, fallback),
                Some(PathBuf::from(found))
            );
        }
        assert_eq!(audio.resolve("SE/Nope.wav", "SE"), None);
        let decoded = audio.decode("SE/step.wav", "SE").expect("decodes");
        assert_eq!((decoded.channels, decoded.sample_rate), (1, 8000));
        assert!(audio.bytes("BGM/theme.wav", "BGM").is_some());
        assert!(audio.decode("SE/Nope.wav", "SE").is_none());
    }

    #[test]
    fn pans_by_fading_the_far_side() {
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 0.0));
        assert_eq!(pan_gains(0.5), (0.5, 1.0));
        assert_eq!(pan_gains(7.0), (0.0, 1.0));
    }

    #[test]
    fn missing_files_and_devices_do_not_panic() {
        let audio = DesktopAudio::silent(None);
        assert!(!audio.has_output());
        audio.play_sound(&sound("SE/Nope.ogg"));
        audio.play_bgm(&track("BGM/Nope.ogg"));
        audio.set_bgm_level(0.5);
        audio.play_bgs(1, &track("BGS/Nope.ogg"));
        audio.set_bgs_level(1, 0.5);
        audio.stop_bgs(1);
        audio.stop_sounds(None);
        audio.stop_bgm();
        assert!(audio.decode("SE/Nope.ogg", "SE").is_none());
        // A directory without the file, a non-audio file, and MIDI.
        let dir = std::env::temp_dir().join(format!("easywolf-audio-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        std::fs::write(dir.join("SE/bad.ogg"), b"not vorbis").unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        assert!(audio.decode("SE/missing.ogg", "SE").is_none());
        assert!(audio.decode("SE/bad.ogg", "SE").is_none());
        assert!(audio.decode("BGM/Town.mid", "BGM").is_none());
        assert!(audio.reported.borrow().contains("BGM/Town.mid"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 16-bit PCM WAV file of `samples` (interleaved).
    pub(crate) fn wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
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

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("SE")).unwrap();
        dir
    }

    #[test]
    fn small_buffers_are_those_the_device_takes() {
        use cpal::SupportedBufferSize::{Range, Unknown};
        let range = |min, max| Range { min, max };
        assert_eq!(
            low_latency_buffers(&range(64, 8192), None),
            [1024, 512, 2048]
        );
        assert_eq!(low_latency_buffers(&range(256, 512), None), [512]);
        assert_eq!(
            low_latency_buffers(&range(300, 4096), None),
            [1024, 512, 2048]
        );
        assert_eq!(low_latency_buffers(&range(1024, 8192), None), [1024, 2048]);
        assert_eq!(
            low_latency_buffers(&range(16, 128), None),
            Vec::<u32>::new()
        );
        assert_eq!(low_latency_buffers(&Unknown, None), [1024, 512, 2048]);
    }

    #[test]
    fn a_requested_buffer_is_tried_first() {
        use cpal::SupportedBufferSize::{Range, Unknown};
        let range = Range { min: 64, max: 8192 };
        assert_eq!(
            low_latency_buffers(&range, Some(256)),
            [256, 1024, 512, 2048]
        );
        assert_eq!(low_latency_buffers(&range, Some(512)), [512, 1024, 2048]);
        // One the device refuses is dropped; none asks nothing of it.
        assert_eq!(low_latency_buffers(&range, Some(16384)), [1024, 512, 2048]);
        assert_eq!(
            low_latency_buffers(&Unknown, Some(4096)),
            [4096, 1024, 512, 2048]
        );
        assert_eq!(requested_buffer(Some("256")), Some(256));
        assert_eq!(requested_buffer(Some(" 2048 ")), Some(2048));
        assert_eq!(requested_buffer(Some("0")), None);
        assert_eq!(requested_buffer(Some("fast")), None);
        assert_eq!(requested_buffer(None), None);
    }

    fn stereo(samples: &[f32]) -> DecodedSound {
        DecodedSound {
            channels: 2,
            sample_rate: 44_100,
            samples: Arc::from(samples),
        }
    }

    #[test]
    fn a_direct_sound_plays_from_its_first_sample_and_reports_its_end() {
        let (controller, mut stream) = mixer::<f32>(2, 44_100);
        let sound = stereo(&[0.5, -0.5, 0.25, -0.25]);
        let handle = play_direct_on_mixer(&controller, PcmSource::new(&sound));
        assert!(handle.is_playing());
        // No leading silence, and the stereo kept.
        let played: Vec<f32> = stream.by_ref().take(4).collect();
        assert_eq!(played, [0.5, -0.5, 0.25, -0.25]);
        // The mixer drops the sound once it has run out.
        assert_eq!(stream.next(), None);
        assert!(!handle.is_playing());
    }

    #[test]
    fn direct_sounds_mix_and_stop_on_request() {
        let (controller, mut stream) = mixer::<f32>(2, 44_100);
        let long = stereo(&[0.25; 400]);
        let first = play_direct_on_mixer(&controller, PcmSource::new(&long));
        let second = play_direct_on_mixer(&controller, PcmSource::new(&long));
        let mixed: Vec<f32> = stream.by_ref().take(4).collect();
        assert_eq!(mixed, [0.5; 4]);
        first.stop();
        // The stopped sound leaves at its next sample; the other goes on.
        let rest: Vec<f32> = stream.by_ref().take(4).collect();
        assert_eq!(rest, [0.25; 4]);
        assert!(!first.is_playing());
        assert!(second.is_playing());
        second.stop();
        assert_eq!(stream.next(), None);
        assert!(!second.is_playing());
    }

    #[test]
    fn a_dropped_mixer_ends_its_sounds() {
        let (controller, stream) = mixer::<f32>(2, 44_100);
        let handle = play_direct_on_mixer(&controller, PcmSource::new(&stereo(&[0.5; 8])));
        drop(stream);
        drop(controller);
        assert!(!handle.is_playing());
    }

    #[test]
    fn a_sink_queued_before_it_joins_has_no_leading_silence() {
        let (controller, mut stream) = mixer::<f32>(2, 44_100);
        let sink = play_on_mixer(&controller, PcmSource::new(&stereo(&[0.5; 4000])));
        let played: Vec<f32> = stream.by_ref().take(8).collect();
        assert!(played.iter().all(|sample| *sample != 0.0), "{played:?}");
        sink.stop();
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
        let dir = scratch_dir("pcm-hit");
        let file = dir.join("SE/Beep.wav");
        std::fs::write(&file, wav(2, 22_050, &[0, 16_384, -16_384, 32_767])).unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));

        let first = audio.decode("SE/Beep.wav", "SE").expect("decodes");
        assert_eq!((first.channels, first.sample_rate), (2, 22_050));
        assert_eq!(first.samples.len(), 4);
        assert!((first.samples[1] - 0.5).abs() < 1e-3);

        // The second play neither reads the file nor runs the decoder: a
        // changed file is not noticed.
        std::fs::write(&file, wav(1, 8_000, &[1, 2, 3])).unwrap();
        let second = audio.decode("SE/Beep.wav", "SE").expect("cache hit");
        assert!(Arc::ptr_eq(&first.samples, &second.samples));
        assert_eq!(audio.cache.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_decoded_sound_cache_is_bounded() {
        let dir = scratch_dir("pcm-bound");
        for n in 0..=SOUND_CACHE_LIMIT {
            std::fs::write(dir.join(format!("SE/{n}.wav")), wav(1, 8_000, &[0, 1])).unwrap();
        }
        let audio = DesktopAudio::silent(Some(dir.clone()));
        for n in 0..SOUND_CACHE_LIMIT {
            audio.decode(&format!("SE/{n}.wav"), "SE").unwrap();
        }
        assert_eq!(audio.cache.borrow().len(), SOUND_CACHE_LIMIT);
        // One more than the limit empties the cache before inserting.
        audio
            .decode(&format!("SE/{SOUND_CACHE_LIMIT}.wav"), "SE")
            .unwrap();
        assert_eq!(audio.cache.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bgm_cache_respects_four_track_limit() {
        let dir = scratch_dir("bgm-bound");
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        for n in 0..=BGM_CACHE_LIMIT {
            std::fs::write(dir.join(format!("BGM/{n}.wav")), wav(1, 8_000, &[0, 1])).unwrap();
        }
        let audio = DesktopAudio::silent(Some(dir.clone()));
        assert_eq!(BGM_CACHE_LIMIT, 4);
        for n in 0..BGM_CACHE_LIMIT {
            audio.bytes(&format!("BGM/{n}.wav"), "BGM").unwrap();
        }
        assert_eq!(audio.music_bytes.borrow().len(), BGM_CACHE_LIMIT);
        // A fifth track empties the cache before it is kept.
        audio
            .bytes(&format!("BGM/{BGM_CACHE_LIMIT}.wav"), "BGM")
            .unwrap();
        assert_eq!(audio.music_bytes.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_stream_facts_become_the_buffer_delay() {
        let facts = StreamFacts {
            sample_rate: 48_000,
            buffer_frames: 480,
        };
        let telemetry = facts.telemetry(3);
        assert!((telemetry.latency_ms - 10.0).abs() < 1e-3);
        assert_eq!(telemetry.xruns, 3);
        assert!(telemetry.low_latency);
        assert!(DesktopAudio::silent(None).probe().is_none());
    }

    fn track(file: &str) -> BgmTrack {
        BgmTrack::from_percents(file.to_owned(), 100, 100)
    }

    #[test]
    fn midi_without_a_soundfont_warns_once_for_all_tracks() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(dir.join("BGM/A.mid"), crate::midi::tests::one_note_midi()).unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn midi_with_a_soundfont_becomes_a_stereo_source() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-sf-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(dir.join("BGM/A.mid"), crate::midi::tests::one_note_midi()).unwrap();
        std::fs::write(dir.join("BGM/Bad.mid"), b"MThd").unwrap();
        // The SoundFont is read in the background; a missing one only
        // ends the source once the load fails.
        let missing = SoundFontSource::File(dir.join("missing.sf2"));
        let audio = DesktopAudio::silent(Some(dir.clone())).with_soundfont(Some(missing.clone()));
        assert_eq!(audio.soundfont_source(), Some(&missing));
        let source = audio.bgm_source(&track("A.mid")).expect("MIDI source");
        assert_eq!((source.channels(), source.sample_rate()), (2, 44_100));
        // Bad SMF data is reported. Checked through the parser: once the
        // missing SoundFont has failed to load, MIDI tracks skip parsing.
        assert!(audio.parse_midi("BGM/Bad.mid").is_none());
        assert!(audio.reported.borrow().contains("BGM/Bad.mid"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn midi_plays_through_the_built_in_soundfont() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-emb-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(dir.join("BGM/A.mid"), crate::midi::tests::one_note_midi()).unwrap();
        let audio =
            DesktopAudio::silent(Some(dir.clone())).with_soundfont(Some(SoundFontSource::Embedded));
        assert_eq!(audio.soundfont_source(), Some(&SoundFontSource::Embedded));
        let source = audio.bgm_source(&track("A.mid")).expect("MIDI source");
        // Wait for the background load, then the looping note is audible.
        let loader = audio.soundfont.as_ref().unwrap();
        let slot = loader.slot();
        while slot.get().is_none() {
            std::thread::yield_now();
        }
        assert!(!loader.failed());
        let peak = source
            .take(44_100 * 2)
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.01, "peak {peak}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_loose_soundfont_in_data_is_chosen_over_the_built_in_one() {
        let dir = std::env::temp_dir().join(format!("easywolf-midi-loose-{}", std::process::id()));
        let data = dir.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        // The variable outranks every file, so the check needs it unset.
        if std::env::var_os(crate::midi::SOUNDFONT_ENV).is_some() {
            return;
        }
        let loose = data.join("Mine.sf2");
        std::fs::write(&loose, b"").unwrap();
        assert_eq!(find_soundfont(Some(&data)), SoundFontSource::File(loose));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_files_relative_to_data_or_their_folder() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir.clone()));
        let get = dir.join("SE/System_Get2_wolf.ogg");
        assert_eq!(
            audio.resolve("SE/System_Get2_wolf.ogg", "SE"),
            Some(get.clone())
        );
        assert_eq!(
            audio.resolve(r"SE\System_Get2_wolf.ogg", "SE"),
            Some(get.clone())
        );
        assert_eq!(audio.resolve("System_Get2_wolf.ogg", "SE"), Some(get));
        assert_eq!(audio.resolve("SE/Nope.ogg", "SE"), None);
    }

    #[test]
    fn resolves_files_ignoring_case() {
        // The game's paths come from a case-insensitive Windows disk
        // `SE/足音.OGG` finds `se/足音.ogg`, in `Data/` or in the
        // fallback folder.
        let dir = std::env::temp_dir().join(format!("easywolf-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("se")).unwrap();
        std::fs::create_dir_all(dir.join("BGM")).unwrap();
        std::fs::write(dir.join("se/Step.ogg"), b"x").unwrap();
        std::fs::write(dir.join("BGM/Theme.OGG"), b"x").unwrap();
        let audio = DesktopAudio::silent(Some(dir.clone()));
        let step = Some(dir.join("se/Step.ogg"));
        assert_eq!(audio.resolve("SE/STEP.ogg", "SE"), step);
        assert_eq!(audio.resolve(r"SE\step.OGG", "SE"), step);
        assert_eq!(audio.resolve("step.ogg", "SE"), step, "fallback folder");
        let theme = Some(dir.join("BGM/Theme.OGG"));
        assert_eq!(audio.resolve("bgm/theme.ogg", "BGM"), theme);
        assert_eq!(audio.resolve("SE/Nope.ogg", "SE"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_game_sound_effects_decode() {
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir));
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
        let Some(dir) = sample_data() else {
            return;
        };
        let audio = DesktopAudio::silent(Some(dir));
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
    fn sample_game_midi_tracks_parse_and_the_town_theme_renders() {
        let Some(dir) = sample_data() else {
            return;
        };
        // Every track parses with CC #111 loop starts.
        let audio = DesktopAudio::silent(Some(dir.clone()));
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

        // SampleMapA's track (Map Settings): one second of music.
        let Some(soundfont) = crate::midi::tests::test_soundfont() else {
            return;
        };
        let midi = audio.parse_midi("BGM/Town05_Kagamiyomi.mid").unwrap();
        let source = MidiSource::new(
            Arc::new(midi),
            crate::midi::tests::loaded_slot(soundfont),
            true,
        );
        // The first bar (1 s at 120 BPM) only sets the instruments up; the
        // notes start with the CC #111 loop start at tick 960.
        let second: Vec<f32> = source.skip(44_100 * 2).take(44_100 * 2).collect();
        assert_eq!(second.len(), 44_100 * 2);
        let peak = second.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(peak > 0.01, "peak {peak}");
        assert!(second.iter().all(|s| s.is_finite()));
    }
}
