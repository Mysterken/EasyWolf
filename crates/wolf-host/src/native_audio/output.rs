//! The audio output the sinks of a front end's audio engine play into.
//!
//! `rodio`'s own stream (`OutputStream::try_default`, over `cpal`) asks the device for nothing: on
//! Android that is a deep-buffer track, 100 ms and more behind the game. `cpal` 0.15's Oboe backend
//! cannot ask for anything else (its fixed buffer size sets the buffer capacity only, and the
//! performance mode is never set), so on Android the stream is opened with `AAudio` directly (the
//! NDK's `ndk::audio`), for low latency, and fed from a `rodio` mixer exactly as `rodio` feeds its
//! own. If that stream does
//! not open, the default one plays instead. If it is lost later (the device changed), it is
//! opened again with the same mixer: see [`crate::reopen`]. The desktop opens its `cpal` stream the
//! same way.

use std::any::Any;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use rodio::dynamic_mixer::{DynamicMixer, DynamicMixerController};
use rodio::queue::SourcesQueueOutput;
use rodio::source::SeekError;
use rodio::{OutputStream, OutputStreamHandle, PlayError, Sink, Source};
use wolf_render::AudioTelemetry;

use crate::reopen::Event;

/// How the output was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// The low-latency stream.
    LowLatency,
    /// `rodio`'s default stream: the low-latency one did not open, or there is none here.
    Default,
}

/// Where sinks play: a mixer feeding the device.
#[derive(Clone)]
pub enum Mixing {
    /// `rodio`'s own stream.
    Default(OutputStreamHandle),
    /// A mixer the low-latency stream pulls from.
    Direct(Arc<DynamicMixerController<f32>>),
    /// A mixer the low-latency stream pulls from, whose stream is kept alive by a supervisor: a
    /// sound wanted while the stream is down asks for a new one at once.
    Supervised {
        /// The mixer the stream pulls from.
        mixer: Arc<DynamicMixerController<f32>>,
        /// The link to the supervisor of the stream.
        link: StreamLink,
    },
}

impl Mixing {
    /// A new sink playing into this output.
    ///
    /// # Errors
    ///
    /// The output is gone.
    pub fn sink(&self) -> Result<Sink, PlayError> {
        match self {
            Self::Default(handle) => {
                let (sink, queue) = idle_sink();
                handle.play_raw(queue)?;
                Ok(sink)
            }
            Self::Direct(mixer) => {
                let (sink, queue) = idle_sink();
                mixer.add(queue);
                Ok(sink)
            }
            Self::Supervised { mixer, link } => {
                link.wake_if_down();
                let (sink, queue) = idle_sink();
                mixer.add(queue);
                Ok(sink)
            }
        }
    }

    /// A new sink playing `source`, which is queued before the mixer can see the sink.
    ///
    /// [`Self::sink`] adds the empty queue to the mixer first and `append` fills it after: the
    /// mixer runs on the audio callback, and a queue it polls in between has nothing to play, so
    /// the queue fills the gap with 50 ms of silence before the sound. Here the sound is in the
    /// queue when the mixer first asks.
    ///
    /// # Errors
    ///
    /// The output is gone.
    pub fn sink_with<S>(&self, source: S) -> Result<Sink, PlayError>
    where
        S: Source<Item = f32> + Send + 'static,
    {
        let (sink, queue) = idle_sink();
        sink.append(source);
        match self {
            Self::Default(handle) => handle.play_raw(queue)?,
            Self::Direct(mixer) => mixer.add(queue),
            Self::Supervised { mixer, link } => {
                link.wake_if_down();
                mixer.add(queue);
            }
        }
        Ok(sink)
    }
}

/// [`Sink::new_idle`], and the queue to hand to a mixer, which plays the first sound of the sink in
/// the format of that sound.
///
/// A mixer reads the format of what it is given (channels, rate, length of the first span) when it
/// is added. `rodio` 0.20's queue starts out holding an empty mono 48 kHz source, so a fresh
/// queue reports that format and a span of 512 samples; the sound appended after that is then read
/// as 512 mono samples, the first 256 frames of a stereo sound played at twice their speed.
pub fn idle_sink() -> (Sink, impl Source<Item = f32> + Send + use<>) {
    let (sink, queue) = Sink::new_idle();
    (sink, FirstSpan::new(queue))
}

/// Where a [`FirstSpan`] is in announcing its format.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Announced {
    /// Nothing has asked yet.
    Nothing,
    /// A first span of no samples was announced; the mixer asks for the length again at once, and
    /// the format after that.
    Empty,
    /// The queue has moved on to its first source: the format reported is the queue's.
    Settled,
}

/// A sink's queue whose first announced span has no samples. The mixer that was just handed it
/// asks again at once, and the queue is then on its first source (or its silence), so the format
/// the mixer reads is the right one. After that it is the queue itself.
struct FirstSpan {
    state: RefCell<FirstSpanState>,
}

struct FirstSpanState {
    queue: SourcesQueueOutput<f32>,
    announced: Announced,
    /// The sample read to move the queue onto its first source.
    pending: Option<f32>,
}

impl FirstSpan {
    fn new(queue: SourcesQueueOutput<f32>) -> Self {
        Self {
            state: RefCell::new(FirstSpanState {
                queue,
                announced: Announced::Nothing,
                pending: None,
            }),
        }
    }
}

impl FirstSpanState {
    fn settle(&mut self) {
        if self.announced != Announced::Settled {
            self.announced = Announced::Settled;
            self.pending = self.queue.next();
        }
    }
}

impl Iterator for FirstSpan {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let state = self.state.get_mut();
        state.settle();
        state.pending.take().or_else(|| state.queue.next())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let state = self.state.borrow();
        let (lower, _) = state.queue.size_hint();
        (lower + usize::from(state.pending.is_some()), None)
    }
}

impl Source for FirstSpan {
    fn current_frame_len(&self) -> Option<usize> {
        let mut state = self.state.borrow_mut();
        match state.announced {
            Announced::Nothing => {
                state.announced = Announced::Empty;
                return Some(0);
            }
            Announced::Empty => state.settle(),
            Announced::Settled => {}
        }
        let pending = usize::from(state.pending.is_some());
        let channels = usize::from(state.queue.channels().max(1));
        state.queue.current_frame_len().map(|left| {
            // The queue counts the samples left, or a flat 512 when the source cannot say. Either
            // way the span is whole frames, so that no span starts in the middle of one.
            let span = left + pending;
            (span - span % channels).max(span.min(channels))
        })
    }

    fn channels(&self) -> u16 {
        self.state.borrow().queue.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.state.borrow().queue.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), SeekError> {
        self.state.get_mut().queue.try_seek(pos)
    }
}

/// An open output device. Dropping it stops all audio.
pub struct Output {
    /// Where the sinks play.
    pub mixing: Mixing,
    /// How the device was opened.
    pub opened: Opened,
    /// Timing figures and the wake-up of a supervised stream; `None` for `rodio`'s own.
    link: Option<StreamLink>,
    /// The rate the mixer runs at, where it is known ([`Self::with_mixer_rate`]).
    mixer_rate: Option<u32>,
    _stream: Box<dyn Any>,
}

impl Output {
    /// An output: where its sinks play, how it was opened, the link of a supervised stream (`None`
    /// for `rodio`'s own) and whatever keeps the stream alive for as long as the output lives.
    pub fn new(
        mixing: Mixing,
        opened: Opened,
        link: Option<StreamLink>,
        keep_alive: Box<dyn Any>,
    ) -> Self {
        Self {
            mixing,
            opened,
            link,
            mixer_rate: None,
            _stream: keep_alive,
        }
    }

    /// The output, its mixer running at `rate` Hz (the rate of the stream it was made for).
    #[must_use]
    pub fn with_mixer_rate(mut self, rate: u32) -> Self {
        self.mixer_rate = Some(rate);
        self
    }

    /// The rate the mixer runs at: the device's own rate for a stream opened at it (the native
    /// rate of an `AAudio` stream); `None` where it is not known (`rodio`'s own stream). A source
    /// made at this rate (MIDI synthesis) is mixed without resampling.
    pub fn mixer_rate(&self) -> Option<u32> {
        self.mixer_rate
    }

    /// What the stream reports of its timing and health, for the developer HUD.
    pub fn telemetry(&self) -> Option<AudioTelemetry> {
        self.link.as_ref().map(StreamLink::telemetry)
    }

    /// Asks the supervisor of the stream for a new one now, when none is open.
    pub fn wake(&self) {
        if let Some(link) = &self.link {
            link.wake_if_down();
        }
    }

    /// The handle that outlives the borrow of the output: for the control the host keeps.
    pub fn link(&self) -> Option<StreamLink> {
        self.link.clone()
    }
}

/// Opens the output: `low_latency` where it opens, else (or when it does not) the default stream,
/// with one log line saying so.
///
/// # Errors
///
/// No stream opens.
pub fn open(low_latency: impl FnOnce() -> Result<Output, String>) -> Result<Output, String> {
    let (output, _) = open_with(low_latency, open_default)?;
    Ok(output)
}

/// `rodio`'s own stream, with the device's own buffer.
///
/// # Errors
///
/// There is no output device.
pub fn open_default() -> Result<Output, String> {
    let (stream, handle) = OutputStream::try_default().map_err(|error| error.to_string())?;
    Ok(Output::new(
        Mixing::Default(handle),
        Opened::Default,
        None,
        Box::new(stream),
    ))
}

/// `low_latency`, or `default` when it fails (one warning says why, and never silence). Returns
/// what opened and how.
///
/// # Errors
///
/// Both fail: the error of `default`.
pub fn open_with<T>(
    low_latency: impl FnOnce() -> Result<T, String>,
    default: impl FnOnce() -> Result<T, String>,
) -> Result<(T, Opened), String> {
    match low_latency() {
        Ok(output) => Ok((output, Opened::LowLatency)),
        Err(reason) => {
            log::warn!("low-latency audio did not open ({reason}); using the default stream");
            default().map(|output| (output, Opened::Default))
        }
    }
}

/// Frames of the device buffer for a stream whose hardware moves `burst` frames at a time: a whole
/// number of bursts, at least two and at least [`MIN_BUFFER_FRAMES`], so a callback that runs
/// late by one burst does not underrun. The default asks for a deep buffer of a hundred
/// milliseconds and more.
pub fn buffer_frames(burst: i32) -> i32 {
    let burst = burst.max(1);
    let bursts = (MIN_BUFFER_FRAMES + burst - 1) / burst;
    burst * bursts.max(2)
}

/// The least frames of the device buffer: 4 ms at 48 kHz, two bursts of the usual 96 frames.
pub const MIN_BUFFER_FRAMES: i32 = 192;

/// What the device's callback reads: the samples of a mixer, which arrives after the stream
/// opened (its rate is the stream's, known only then). Until it does the callback plays silence.
///
/// The mixer plays at the rate of the first stream. A stream opened after the device changed runs
/// at the rate of its own device (earbuds negotiate 44.1 kHz where the speaker runs at 48 kHz), and
/// the feed then resamples what the mixer plays to it, linearly, so the pitch and speed of every
/// sound playing hold.
pub struct MixerFeed {
    mixer: Option<DynamicMixer<f32>>,
    arriving: Receiver<DynamicMixer<f32>>,
    /// The rate the mixer plays at, once it is here.
    mixer_rate: u32,
    /// The rate of the stream being fed; 0 until it is known (no resampling).
    stream_rate: u32,
    /// Mixer frames per frame of the stream, when the two rates differ.
    step: Option<f64>,
    /// How far the next output frame is past `prev`, in mixer frames.
    phase: f64,
    prev: (f32, f32),
    curr: (f32, f32),
    primed: bool,
}

impl MixerFeed {
    /// The feed, and where its mixer is sent.
    pub fn new() -> (Self, Sender<DynamicMixer<f32>>) {
        let (sender, arriving) = channel();
        let feed = Self {
            mixer: None,
            arriving,
            mixer_rate: 0,
            stream_rate: 0,
            step: None,
            phase: 0.0,
            prev: (0.0, 0.0),
            curr: (0.0, 0.0),
            primed: false,
        };
        (feed, sender)
    }

    /// The rate of the stream this feed now fills: the mixer's frames are resampled to it where
    /// the two differ, and passed through as they are where they match (or one is not known).
    pub fn set_stream_rate(&mut self, stream_rate: u32) {
        self.stream_rate = stream_rate;
        self.primed = false;
        self.refresh_step();
    }

    /// The rate the mixer plays at, once it has arrived.
    pub fn mixer_rate(&self) -> Option<u32> {
        self.mixer.is_some().then_some(self.mixer_rate)
    }

    fn refresh_step(&mut self) {
        self.step =
            (self.mixer_rate != 0 && self.stream_rate != 0 && self.mixer_rate != self.stream_rate)
                .then(|| f64::from(self.mixer_rate) / f64::from(self.stream_rate));
    }

    /// Takes the mixer when it has been sent.
    fn receive(&mut self) {
        if self.mixer.is_none()
            && let Ok(mixer) = self.arriving.try_recv()
        {
            self.mixer_rate = mixer.sample_rate();
            self.mixer = Some(mixer);
            self.refresh_step();
        }
    }

    fn frame_of(mixer: &mut DynamicMixer<f32>) -> (f32, f32) {
        let left = mixer.next().unwrap_or(0.0);
        let right = mixer.next().unwrap_or(0.0);
        (left, right)
    }

    /// The next frame of the stream, resampled from the mixer's at `step` mixer frames each.
    fn resampled_frame(
        mixer: &mut DynamicMixer<f32>,
        state: &mut (f64, (f32, f32), (f32, f32), bool),
        step: f64,
    ) -> (f32, f32) {
        let (phase, prev, curr, primed) = state;
        if !*primed {
            *prev = Self::frame_of(mixer);
            *curr = Self::frame_of(mixer);
            *phase = 0.0;
            *primed = true;
        }
        while *phase >= 1.0 {
            *phase -= 1.0;
            *prev = *curr;
            *curr = Self::frame_of(mixer);
        }
        #[allow(clippy::cast_possible_truncation)]
        let t = *phase as f32;
        let frame = (
            prev.0 + (curr.0 - prev.0) * t,
            prev.1 + (curr.1 - prev.1) * t,
        );
        *phase += step;
        frame
    }

    /// Fills `frames` (left, right) with the next samples of the mixer; silence where it has no
    /// sound, and until it arrives. Takes no lock and allocates nothing once the mixer is there.
    pub fn fill_frames(&mut self, frames: &mut [(f32, f32)]) {
        self.receive();
        let Some(mixer) = self.mixer.as_mut() else {
            frames.fill((0.0, 0.0));
            return;
        };
        if let Some(step) = self.step {
            let mut state = (self.phase, self.prev, self.curr, self.primed);
            for frame in frames {
                *frame = Self::resampled_frame(mixer, &mut state, step);
            }
            (self.phase, self.prev, self.curr, self.primed) = state;
            return;
        }
        for frame in frames {
            *frame = Self::frame_of(mixer);
        }
    }

    /// [`fill_frames`](Self::fill_frames) for the interleaved `f32` samples a device hands over
    /// (left, right, left, right ...): the same samples, as a flat slice.
    pub fn fill_interleaved(&mut self, samples: &mut [f32]) {
        self.receive();
        let Some(mixer) = self.mixer.as_mut() else {
            samples.fill(0.0);
            return;
        };
        if let Some(step) = self.step {
            let mut state = (self.phase, self.prev, self.curr, self.primed);
            for pair in samples.chunks_mut(2) {
                let (left, right) = Self::resampled_frame(mixer, &mut state, step);
                pair[0] = left;
                if let Some(slot) = pair.get_mut(1) {
                    *slot = right;
                }
            }
            (self.phase, self.prev, self.curr, self.primed) = state;
            return;
        }
        for sample in samples {
            *sample = mixer.next().unwrap_or(0.0);
        }
    }
}

/// A [`MixerFeed`] that the callbacks of one stream after another read, so that a stream opened
/// after the device changed goes on with the mixer, and with every sound playing in it.
#[derive(Clone)]
pub struct SharedFeed(Arc<Mutex<MixerFeed>>);

impl SharedFeed {
    /// Creates a shared feed over `feed`.
    pub fn new(feed: MixerFeed) -> Self {
        Self(Arc::new(Mutex::new(feed)))
    }

    /// [`MixerFeed::set_stream_rate`], for the stream about to be started (no callback of the
    /// stream that was lost is running any more, so the lock is free; if it is not, it is waited
    /// for, as this is not the audio thread).
    pub fn set_stream_rate(&self, stream_rate: u32) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_stream_rate(stream_rate);
    }

    /// The rate the mixer plays at, once it has arrived.
    pub fn mixer_rate(&self) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mixer_rate()
    }

    /// [`MixerFeed::fill_frames`]. Only one stream is open at a time, so the feed is never wanted
    /// by two callbacks; if it is all the same, the later one plays silence rather than wait.
    pub fn fill_frames(&self, frames: &mut [(f32, f32)]) {
        match self.0.try_lock() {
            Ok(mut feed) => feed.fill_frames(frames),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().fill_frames(frames),
            Err(TryLockError::WouldBlock) => frames.fill((0.0, 0.0)),
        }
    }

    /// [`MixerFeed::fill_interleaved`], with the same lock rules as [`fill_frames`](Self::fill_frames).
    pub fn fill_interleaved(&self, samples: &mut [f32]) {
        match self.0.try_lock() {
            Ok(mut feed) => feed.fill_interleaved(samples),
            Err(TryLockError::Poisoned(poisoned)) => {
                poisoned.into_inner().fill_interleaved(samples)
            }
            Err(TryLockError::WouldBlock) => samples.fill(0.0),
        }
    }
}

/// The timing and health figures of the output stream, written by the audio threads and read by
/// the HUD without a lock: every figure is one atomic.
#[derive(Default)]
pub struct SharedAudioTelemetry {
    /// How long a frame written now takes to be heard, in microseconds.
    latency_us: AtomicU32,
    /// The device buffer, in microseconds.
    buffer_us: AtomicU32,
    sample_rate: AtomicU32,
    burst_frames: AtomicU32,
    buffer_frames: AtomicU32,
    low_latency: AtomicBool,
    xruns: AtomicU32,
    reopens: AtomicU32,
    /// Whether a stream is open and running.
    alive: AtomicBool,
    /// The generation of the stream under way ([`crate::reopen::Event::Lost`]).
    generation: AtomicU64,
}

/// The exponential smoothing of the measured latency: 4 parts of what was, 1 of what was just
/// measured, so a single odd timestamp does not jump the figure.
const LATENCY_SMOOTHING: u32 = 5;

/// The most a hardware latency can be believed to be.
const MAX_LATENCY_US: i128 = 2_000_000;

impl SharedAudioTelemetry {
    /// The figures as the HUD shows them.
    #[allow(clippy::cast_precision_loss)]
    pub fn snapshot(&self) -> AudioTelemetry {
        let ms = |us: &AtomicU32| us.load(Ordering::Relaxed) as f32 / 1000.0;
        AudioTelemetry {
            latency_ms: ms(&self.latency_us),
            buffer_ms: ms(&self.buffer_us),
            sample_rate: self.sample_rate.load(Ordering::Relaxed),
            burst_frames: self.burst_frames.load(Ordering::Relaxed),
            buffer_frames: self.buffer_frames.load(Ordering::Relaxed),
            low_latency: self.low_latency.load(Ordering::Relaxed),
            xruns: self.xruns.load(Ordering::Relaxed),
            reopens: self.reopens.load(Ordering::Relaxed),
        }
    }

    /// A stream opened: its format and buffer. Until a timestamp says otherwise the latency is the
    /// buffer, and the underruns count from zero again.
    pub fn stream_opened(
        &self,
        generation: u64,
        sample_rate: u32,
        burst: u32,
        buffer: u32,
        low_latency: bool,
    ) {
        let buffer_us = frames_to_us(i64::from(buffer), sample_rate);
        self.sample_rate.store(sample_rate, Ordering::Relaxed);
        self.burst_frames.store(burst, Ordering::Relaxed);
        self.buffer_frames.store(buffer, Ordering::Relaxed);
        self.low_latency.store(low_latency, Ordering::Relaxed);
        self.buffer_us.store(buffer_us, Ordering::Relaxed);
        self.latency_us.store(buffer_us, Ordering::Relaxed);
        self.xruns.store(0, Ordering::Relaxed);
        self.generation.store(generation, Ordering::Relaxed);
        self.alive.store(true, Ordering::Release);
    }

    /// The stream was replaced by one of the supervisor: counts a reopen.
    pub fn note_reopen(&self) {
        self.reopens.fetch_add(1, Ordering::Relaxed);
    }

    /// The stream of `generation` was lost. One that was replaced already reports late, and the
    /// stream under way is not down for that.
    pub fn stream_lost(&self, generation: u64) {
        if self.generation.load(Ordering::Relaxed) == generation {
            self.alive.store(false, Ordering::Release);
        }
    }

    /// Whether a stream is open.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// The underruns the stream under way has counted.
    pub fn set_xruns(&self, xruns: u32) {
        self.xruns.store(xruns, Ordering::Relaxed);
    }

    /// One more underrun or error of the stream under way, for a stream that reports them one at a
    /// time instead of keeping a count.
    pub fn note_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }

    /// Folds a measured hardware latency into the figure shown.
    pub fn note_latency_us(&self, measured: u32) {
        let before = self.latency_us.load(Ordering::Relaxed);
        let smoothed = (u64::from(before) * u64::from(LATENCY_SMOOTHING - 1) + u64::from(measured))
            / u64::from(LATENCY_SMOOTHING);
        self.latency_us.store(
            u32::try_from(smoothed).unwrap_or(u32::MAX),
            Ordering::Relaxed,
        );
    }
}

/// `frames` frames at `rate` Hz, in microseconds (0 where the rate is not known).
fn frames_to_us(frames: i64, rate: u32) -> u32 {
    let us = i128::from(frames) * 1_000_000 / i128::from(rate.max(1));
    u32::try_from(us.clamp(0, MAX_LATENCY_US)).unwrap_or(u32::MAX)
}

/// How long a frame written now takes to reach the speaker, in microseconds, from a timestamp of
/// the stream: the frame at `frame_position` was at the speaker at `time_ns`, `now_ns` is now,
/// and `frames_written` frames have been written. `None` before the stream has presented a frame
/// (no position yet) or if the figures cannot be right.
pub fn hardware_latency_us(
    frame_position: i64,
    time_ns: i64,
    frames_written: i64,
    now_ns: i64,
    rate: u32,
) -> Option<u32> {
    if frame_position <= 0 || frames_written < frame_position {
        return None;
    }
    let elapsed_ns = i128::from(now_ns.saturating_sub(time_ns).max(0));
    let advanced = elapsed_ns * i128::from(rate) / 1_000_000_000;
    let presented_now = i128::from(frame_position) + advanced;
    let in_flight = (i128::from(frames_written) - presented_now).max(0);
    let us = in_flight * 1_000_000 / i128::from(rate.max(1));
    u32::try_from(us.clamp(0, MAX_LATENCY_US)).ok()
}

/// What outlives the borrow of an [`Output`] for the host that observes and nudges it: the
/// stream's figures, and a way to ask its supervisor for a new stream.
#[derive(Clone)]
pub struct StreamLink {
    telemetry: Arc<SharedAudioTelemetry>,
    events: Sender<Event>,
    /// When the supervisor was last woken, so that a burst of sounds wanted while the device is
    /// away asks once.
    last_wake: Arc<Mutex<Option<Instant>>>,
}

/// The least time between two wake-ups sent for sounds wanted while no stream is open.
const WAKE_EVERY: Duration = Duration::from_secs(1);

impl StreamLink {
    /// Creates a link that reports to `telemetry` and wakes the supervisor through `events`.
    pub fn new(telemetry: Arc<SharedAudioTelemetry>, events: Sender<Event>) -> Self {
        Self {
            telemetry,
            events,
            last_wake: Arc::default(),
        }
    }

    /// The figures of the stream.
    pub fn telemetry(&self) -> AudioTelemetry {
        self.telemetry.snapshot()
    }

    /// Asks for a new stream now, if none is open and nobody asked within the last second.
    pub fn wake_if_down(&self) {
        if self.telemetry.is_alive() {
            return;
        }
        let mut last = self
            .last_wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        if last.is_some_and(|at| now.saturating_duration_since(at) < WAKE_EVERY) {
            return;
        }
        *last = Some(now);
        // The supervisor is gone if the output was dropped or it gave up.
        let _ = self.events.send(Event::Wake);
    }

    /// Asks for a new stream now, whether or not one is open (the app is back): a supervisor with
    /// a stream under way ignores it.
    pub fn wake(&self) {
        let _ = self.events.send(Event::Wake);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_audio::{DecodedSound, PcmSource};
    use pretty_assertions::assert_eq;
    use rodio::dynamic_mixer;
    use std::cell::Cell;

    const RATE: u32 = 48_000;

    /// A feed with its mixer already there, and the controller sounds are added to.
    fn feed() -> (MixerFeed, Arc<DynamicMixerController<f32>>) {
        let (mut feed, mixer_in) = MixerFeed::new();
        let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, RATE);
        mixer_in.send(mixer).unwrap();
        feed.fill_frames(&mut []);
        (feed, controller)
    }

    fn source_of(frames: &[(f32, f32)]) -> PcmSource {
        let samples: Vec<f32> = frames.iter().flat_map(|(l, r)| [*l, *r]).collect();
        PcmSource::new(&DecodedSound {
            channels: 2,
            sample_rate: RATE,
            samples: samples.into(),
        })
    }

    /// A stereo sound at the mixer's rate: left counts up from 1, right is its negative.
    fn ramp(frames: usize) -> Vec<(f32, f32)> {
        (1..=frames)
            .map(|n| (n as f32 / 1000.0, -(n as f32) / 1000.0))
            .collect()
    }

    /// A stereo sound of the one value `level`.
    fn steady(frames: usize, level: f32) -> PcmSource {
        source_of(&vec![(level, level); frames])
    }

    fn pull(feed: &mut MixerFeed, callback: usize, total: usize) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        while out.len() < total {
            let mut frames = vec![(9.0, 9.0); callback.min(total - out.len())];
            feed.fill_frames(&mut frames);
            out.extend(frames);
        }
        out
    }

    #[test]
    fn the_callback_reads_the_mixer_the_same_whatever_its_size() {
        let mut expected = ramp(300);
        expected.resize(400, (0.0, 0.0));
        for callback in [1, 96, 240, 480, 512, 1000] {
            let (mut feed, controller) = feed();
            controller.add(source_of(&ramp(300)));
            let played = pull(&mut feed, callback, 400);
            assert_eq!(played, expected, "callbacks of {callback} frames");
        }
    }

    #[test]
    fn the_interleaved_callback_reads_the_same_samples_as_the_frame_callback() {
        let framed = {
            let (mut feed, controller) = feed();
            controller.add(source_of(&ramp(300)));
            pull(&mut feed, 96, 400)
        };
        let expected: Vec<f32> = framed.iter().flat_map(|(l, r)| [*l, *r]).collect();
        for callback in [2, 192, 960] {
            let (feed, controller) = feed();
            let feed = SharedFeed::new(feed);
            controller.add(source_of(&ramp(300)));
            let mut played = Vec::new();
            while played.len() < expected.len() {
                let mut samples = vec![9.0; callback.min(expected.len() - played.len())];
                feed.fill_interleaved(&mut samples);
                played.extend(samples);
            }
            assert_eq!(played, expected, "callbacks of {callback} samples");
        }
    }

    #[test]
    fn until_the_mixer_arrives_the_interleaved_callback_plays_silence_then_the_mixer() {
        let (feed, mixer_in) = MixerFeed::new();
        let feed = SharedFeed::new(feed);
        let mut samples = vec![9.0; 64];
        feed.fill_interleaved(&mut samples);
        assert!(samples.iter().all(|s| *s == 0.0));
        let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, RATE);
        mixer_in.send(mixer).unwrap();
        controller.add(source_of(&ramp(4)));
        let mut samples = vec![9.0; 8];
        feed.fill_interleaved(&mut samples);
        assert_eq!(
            samples,
            vec![0.001, -0.001, 0.002, -0.002, 0.003, -0.003, 0.004, -0.004]
        );
    }

    #[test]
    fn until_the_mixer_arrives_the_callback_plays_silence_then_the_mixer() {
        let (mut feed, mixer_in) = MixerFeed::new();
        assert!(pull(&mut feed, 64, 128).iter().all(|f| *f == (0.0, 0.0)));
        let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, RATE);
        mixer_in.send(mixer).unwrap();
        controller.add(source_of(&ramp(10)));
        assert_eq!(pull(&mut feed, 5, 10), ramp(10));
    }

    #[test]
    fn a_sink_of_the_direct_mixer_plays_and_a_second_one_mixes_with_it() {
        let (mut feed, controller) = feed();
        let mixing = Mixing::Direct(controller);
        let first = mixing.sink().unwrap();
        first.append(steady(20_000, 0.25));
        let played = pull(&mut feed, 240, 2_000);
        assert!(played.iter().all(|f| *f == (0.25, 0.25)));
        let second = mixing.sink().unwrap();
        second.append(steady(20_000, 0.125));
        // Whatever the second sink's start, it ends up added to the first one.
        let both = pull(&mut feed, 240, 4_000);
        assert_eq!(both.last(), Some(&(0.375, 0.375)));
    }

    /// A source whose frame never ends, like the MIDI synthesizer: stereo, the ramp forever.
    struct Endless {
        n: u32,
        rate: u32,
    }

    impl Iterator for Endless {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            self.n += 1;
            let frame = (self.n - 1) / 2 + 1;
            let value = frame as f32 / 1000.0;
            Some(if self.n % 2 == 1 { value } else { -value })
        }
    }

    impl rodio::Source for Endless {
        fn current_frame_len(&self) -> Option<usize> {
            None
        }

        fn channels(&self) -> u16 {
            2
        }

        fn sample_rate(&self) -> u32 {
            self.rate
        }

        fn total_duration(&self) -> Option<std::time::Duration> {
            None
        }
    }

    fn pcm(channels: u16, sample_rate: u32, samples: Vec<f32>) -> PcmSource {
        PcmSource::new(&DecodedSound {
            channels,
            sample_rate,
            samples: samples.into(),
        })
    }

    /// `frames` of what `source` sounds like through a fresh sink of the direct mixer.
    fn through_sink<S>(source: S, frames: usize) -> Vec<(f32, f32)>
    where
        S: rodio::Source<Item = f32> + Send + 'static,
    {
        let (mut feed, controller) = feed();
        let sink = Mixing::Direct(controller).sink().unwrap();
        sink.append(source);
        pull(&mut feed, 240, frames)
    }

    /// `frames` of what `source` sounds like added to the mixer itself, in its own format: the
    /// reference a sink must match.
    fn through_mixer<S>(source: S, frames: usize) -> Vec<(f32, f32)>
    where
        S: rodio::Source<Item = f32> + Send + 'static,
    {
        let (mut feed, controller) = feed();
        controller.add(source);
        pull(&mut feed, 240, frames)
    }

    #[test]
    fn a_stereo_sound_of_a_sink_is_heard_from_its_first_frame() {
        assert_eq!(through_sink(source_of(&ramp(1_000)), 1_000), ramp(1_000));
    }

    #[test]
    fn a_mono_sound_of_a_sink_is_heard_from_its_first_frame() {
        let samples: Vec<f32> = (1..=1_000).map(|n| n as f32 / 1000.0).collect();
        let played = through_sink(pcm(1, RATE, samples.clone()), 1_000);
        let expected: Vec<_> = samples.iter().map(|s| (*s, *s)).collect();
        assert_eq!(played, expected);
    }

    #[test]
    fn a_sound_shorter_than_the_first_span_of_a_sink_is_heard_whole() {
        let mut expected = ramp(10);
        expected.resize(400, (0.0, 0.0));
        assert_eq!(through_sink(source_of(&ramp(10)), 400), expected);
    }

    #[test]
    fn a_sound_at_another_rate_is_converted_from_its_first_frame() {
        let samples: Vec<f32> = ramp(1_000).iter().flat_map(|(l, r)| [*l, *r]).collect();
        let slow = || pcm(2, RATE / 2, samples.clone());
        assert_eq!(through_sink(slow(), 1_200), through_mixer(slow(), 1_200));
    }

    #[test]
    fn a_sound_is_converted_from_its_first_frame_by_a_mixer_of_another_rate() {
        // A converting mixer reads from the queue while the sink is being added.
        let play = |through_sink: bool| {
            let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, 44_100);
            let (mut feed, mixer_in) = MixerFeed::new();
            mixer_in.send(mixer).unwrap();
            let sound = source_of(&ramp(1_000));
            if through_sink {
                let sink = Mixing::Direct(controller).sink().unwrap();
                sink.append(sound);
                sink.detach();
            } else {
                controller.add(sound);
            }
            pull(&mut feed, 240, 1_000)
        };
        assert_eq!(play(true), play(false));
    }

    #[test]
    fn a_source_without_a_frame_length_is_heard_from_its_first_frame() {
        let source = || Endless { n: 0, rate: RATE };
        assert_eq!(through_sink(source(), 1_200), ramp(1_200));
        // At another rate the queue's flat spans are resampled one by one, so the values differ
        // from the mixer's in the last digits; the channels stay where they belong.
        let played = through_sink(Endless { n: 0, rate: 44_100 }, 1_200);
        assert_eq!(played[0], (0.001, -0.001));
        assert!(played.iter().all(|(l, r)| *l > 0.0 && (l + r).abs() < 1e-3));
    }

    #[test]
    fn a_paused_sink_of_the_direct_mixer_is_silent_and_plays_on_when_resumed() {
        let (mut feed, controller) = feed();
        let sink = Mixing::Direct(controller).sink().unwrap();
        sink.append(steady(100_000, 0.5));
        assert!(pull(&mut feed, 240, 1_000).iter().all(|f| *f == (0.5, 0.5)));
        sink.pause();
        // The pause takes effect within a few milliseconds.
        let paused = pull(&mut feed, 240, 2_000);
        assert!(paused.iter().rev().take(1_000).all(|f| *f == (0.0, 0.0)));
        sink.play();
        let resumed = pull(&mut feed, 240, 2_000);
        assert_eq!(resumed.last(), Some(&(0.5, 0.5)));
    }

    /// The callbacks of two streams, one after the other, over the one feed.
    fn swapped_callbacks() -> (SharedFeed, SharedFeed, Arc<DynamicMixerController<f32>>) {
        let (feed, controller) = feed();
        let first = SharedFeed::new(feed);
        (first.clone(), first, controller)
    }

    fn pull_shared(feed: &SharedFeed, total: usize) -> Vec<(f32, f32)> {
        let mut frames = vec![(9.0, 9.0); total];
        feed.fill_frames(&mut frames);
        frames
    }

    #[test]
    fn a_new_callback_goes_on_with_the_sounds_the_old_one_was_playing() {
        let (old, new, controller) = swapped_callbacks();
        controller.add(source_of(&ramp(300)));
        let mut played = pull_shared(&old, 100);
        // The old stream closes; the new one reads the same mixer.
        drop(old);
        played.extend(pull_shared(&new, 200));
        assert_eq!(played, ramp(300));
        // And a sound started after the swap is heard too.
        controller.add(source_of(&ramp(5)));
        assert_eq!(pull_shared(&new, 5), ramp(5));
    }

    #[test]
    fn a_sink_paused_when_the_stream_changed_stays_paused_and_one_that_played_still_plays() {
        let (old, new, controller) = swapped_callbacks();
        let mixing = Mixing::Direct(controller);
        let paused = mixing.sink().unwrap();
        paused.append(steady(100_000, 0.5));
        let playing = mixing.sink().unwrap();
        playing.append(steady(100_000, 0.25));
        // Let the pause take effect before the device goes.
        pull_shared(&old, 2_000);
        paused.pause();
        pull_shared(&old, 2_000);
        drop(old);
        let after = pull_shared(&new, 2_000);
        assert!(after.iter().rev().take(1_000).all(|f| *f == (0.25, 0.25)));
        paused.play();
        let resumed = pull_shared(&new, 2_000);
        assert_eq!(resumed.last(), Some(&(0.75, 0.75)));
    }

    #[test]
    fn a_callback_that_finds_the_feed_taken_plays_silence_instead_of_waiting() {
        let (first, second, controller) = swapped_callbacks();
        controller.add(source_of(&ramp(100)));
        let held = first.0.lock().unwrap();
        assert!(pull_shared(&second, 50).iter().all(|f| *f == (0.0, 0.0)));
        drop(held);
        // Nothing was lost: the sound is still there from its first frame.
        assert_eq!(pull_shared(&second, 100), ramp(100));
    }

    #[test]
    fn the_device_buffer_is_a_few_bursts_of_a_few_hundred_frames() {
        // The usual burst of 96 frames: two of them, 4 ms at 48 kHz.
        assert_eq!(MIN_BUFFER_FRAMES, 192);
        assert_eq!(buffer_frames(96), 192);
        assert_eq!(buffer_frames(192), 384);
        assert_eq!(buffer_frames(240), 480);
        assert_eq!(buffer_frames(128), 256);
        // Never less than two bursts, whatever the burst.
        assert_eq!(buffer_frames(256), 512);
        assert_eq!(buffer_frames(512), 1024);
        assert_eq!(buffer_frames(0), 192);
        assert_eq!(buffer_frames(-3), 192);
    }

    /// The mixer's left channel at output frame `n` of a ramp that rises by one thousandth a
    /// frame, played at `step` mixer frames to a frame of the stream.
    fn ramp_at(n: usize, step: f64) -> f64 {
        (1.0 + n as f64 * step) / 1000.0
    }

    #[test]
    fn mixer_feed_resamples_between_48k_and_44k1() {
        // A straight line is what linear interpolation reproduces exactly: each output frame
        // is the ramp at its own place in time, so the pitch and the speed hold.
        for (stream_rate, frames) in [(44_100, 4_000), (96_000, 4_000), (16_000, 1_500)] {
            let step = f64::from(RATE) / f64::from(stream_rate);
            let (mut feed, controller) = feed();
            controller.add(source_of(&ramp(9_000)));
            feed.set_stream_rate(stream_rate);
            // In callbacks of every size: the phase carries over from one to the next.
            let played = pull(&mut feed, 240, frames);
            for (n, (left, right)) in played.iter().enumerate() {
                let expected = ramp_at(n, step);
                assert!(
                    (f64::from(*left) - expected).abs() < 1e-4,
                    "{stream_rate} Hz, frame {n}: {left} against {expected}"
                );
                assert!((left + right).abs() < 1e-6, "{stream_rate} Hz, frame {n}");
            }
        }
        // The same figures in a different callback size, and through the interleaved callback.
        let (mut feed, controller) = feed();
        controller.add(source_of(&ramp(9_000)));
        feed.set_stream_rate(44_100);
        let framed = pull(&mut feed, 97, 2_000);
        let (feed, controller) = self::feed();
        let feed = SharedFeed::new(feed);
        controller.add(source_of(&ramp(9_000)));
        feed.set_stream_rate(44_100);
        let mut flat = vec![0.0; 4_000];
        for chunk in flat.chunks_mut(192) {
            feed.fill_interleaved(chunk);
        }
        for (n, (left, right)) in framed.iter().enumerate() {
            assert!((left - flat[2 * n]).abs() < 1e-6, "frame {n}");
            assert!((right - flat[2 * n + 1]).abs() < 1e-6, "frame {n}");
        }
        // The rates match, or one is not known: the frames pass as they are.
        for stream_rate in [RATE, 0] {
            let (mut feed, controller) = self::feed();
            controller.add(source_of(&ramp(300)));
            feed.set_stream_rate(stream_rate);
            let mut expected = ramp(300);
            expected.resize(400, (0.0, 0.0));
            assert_eq!(pull(&mut feed, 96, 400), expected, "{stream_rate}");
        }
        // And going back to the mixer's rate after a stream of another one.
        let (mut feed, controller) = self::feed();
        controller.add(source_of(&ramp(300)));
        feed.set_stream_rate(44_100);
        let _ = pull(&mut feed, 50, 50);
        feed.set_stream_rate(RATE);
        assert_eq!(feed.mixer_rate(), Some(RATE));
    }

    #[test]
    fn a_mixer_that_has_not_arrived_plays_silence_whatever_the_stream_rate() {
        let (mut feed, mixer_in) = MixerFeed::new();
        feed.set_stream_rate(44_100);
        assert_eq!(feed.mixer_rate(), None);
        assert!(pull(&mut feed, 64, 128).iter().all(|f| *f == (0.0, 0.0)));
        let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, RATE);
        mixer_in.send(mixer).unwrap();
        controller.add(source_of(&ramp(2_000)));
        let played = pull(&mut feed, 64, 100);
        assert_eq!(feed.mixer_rate(), Some(RATE));
        let step = f64::from(RATE) / 44_100.0;
        assert!((f64::from(played[50].0) - ramp_at(50, step)).abs() < 1e-4);
    }

    #[test]
    fn sink_with_queues_source_before_mixer_polls() {
        for mixing in [false, true] {
            let (mut feed, controller) = feed();
            let direct = Mixing::Direct(controller);
            assert!(!mixing || matches!(direct, Mixing::Direct(_)));
            let sink = direct.sink_with(source_of(&ramp(1_000))).unwrap();
            // The mixer polls at once, on the audio thread: the first frame is the sound's.
            assert_eq!(pull(&mut feed, 1, 1), vec![(0.001, -0.001)]);
            let rest = pull(&mut feed, 240, 999);
            assert_eq!(rest, ramp(1_000)[1..]);
            drop(sink);
        }
        // The order of `sink` then `append` leaves the mixer a moment in which the queue is
        // empty, and the queue fills it with silence: that is what `sink_with` closes.
        let (mut feed, controller) = feed();
        let late = Mixing::Direct(controller).sink().unwrap();
        let polled = pull(&mut feed, 240, 240);
        assert!(polled.iter().all(|f| *f == (0.0, 0.0)));
        late.append(source_of(&ramp(1_000)));
        let after = pull(&mut feed, 240, 4_000);
        let heard = after.iter().position(|f| *f != (0.0, 0.0)).unwrap_or(0);
        assert!(heard > 0, "the sound starts after a pad of silence");
    }

    #[test]
    fn sink_with_plays_whatever_sink_then_append_plays() {
        let frames = ramp(2_000);
        let (mut played_feed, controller) = feed();
        let sink = Mixing::Direct(controller)
            .sink_with(source_of(&frames))
            .unwrap();
        let played = pull(&mut played_feed, 240, 2_000);
        assert_eq!(played, frames);
        sink.detach();
        // A mono sound at another rate is converted from its first frame, as with `sink`.
        let mono: Vec<f32> = (1..=1_000).map(|n| n as f32 / 1000.0).collect();
        let through_with = {
            let (mut played_feed, controller) = feed();
            let _sink = Mixing::Direct(controller)
                .sink_with(pcm(1, 22_050, mono.clone()))
                .unwrap();
            pull(&mut played_feed, 240, 1_500)
        };
        assert_eq!(through_with, through_sink(pcm(1, 22_050, mono), 1_500));
    }

    #[test]
    fn hardware_latency_is_the_frames_in_flight_at_this_moment() {
        // 100 ms were in flight when the frame at 48 000 reached the speaker; 50 ms later 50 ms are.
        let at = |now_ms: i64| {
            hardware_latency_us(
                48_000,
                1_000_000_000,
                52_800,
                now_ms * 1_000_000 + 1_000_000_000,
                48_000,
            )
        };
        assert_eq!(at(0), Some(100_000));
        assert_eq!(at(50), Some(50_000));
        assert_eq!(at(100), Some(0));
        // Past the end of what was written: nothing in flight, not a negative delay.
        assert_eq!(at(500), Some(0));
        // A clock that reads before the timestamp counts as the same moment.
        assert_eq!(
            hardware_latency_us(48_000, 5_000, 52_800, 1_000, 48_000),
            Some(100_000)
        );
        // No frame presented yet, or a position beyond what was written: no figure.
        assert_eq!(hardware_latency_us(0, 0, 4_800, 1_000, 48_000), None);
        assert_eq!(hardware_latency_us(5_000, 0, 4_000, 1_000, 48_000), None);
        // A stream that is hours behind is not believed beyond two seconds.
        assert_eq!(
            hardware_latency_us(1, 0, 10_000_000_000, 0, 48_000),
            Some(2_000_000)
        );
        // 44.1 kHz.
        assert_eq!(
            hardware_latency_us(1_000, 0, 1_441, 0, 44_100),
            Some(10_000)
        );
    }

    #[test]
    fn the_telemetry_follows_the_stream_and_smooths_the_latency() {
        let telemetry = SharedAudioTelemetry::default();
        assert_eq!(telemetry.snapshot(), AudioTelemetry::default());
        assert!(!telemetry.is_alive());
        telemetry.stream_opened(0, 48_000, 96, 192, true);
        let opened = telemetry.snapshot();
        assert_eq!(
            (
                opened.sample_rate,
                opened.burst_frames,
                opened.buffer_frames
            ),
            (48_000, 96, 192)
        );
        assert!(opened.low_latency);
        // The buffer is 4 ms; until the system says more, that is the delay.
        assert!((opened.buffer_ms - 4.0).abs() < 1e-4);
        assert!((opened.latency_ms - 4.0).abs() < 1e-4);
        // One measurement moves it a fifth of the way.
        telemetry.note_latency_us(9_000);
        assert!((telemetry.snapshot().latency_ms - 5.0).abs() < 1e-3);
        telemetry.set_xruns(3);
        telemetry.note_reopen();
        telemetry.note_reopen();
        let seen = telemetry.snapshot();
        assert_eq!((seen.xruns, seen.reopens), (3, 2));
        // The next stream starts its underruns again, and keeps the reopens.
        telemetry.stream_opened(1, 44_100, 96, 288, true);
        let next = telemetry.snapshot();
        assert_eq!((next.xruns, next.reopens, next.sample_rate), (0, 2, 44_100));
        assert!((next.buffer_ms - 288.0 * 1000.0 / 44_100.0).abs() < 1e-2);
        // A late report of the stream before it does not take this one down.
        telemetry.stream_lost(0);
        assert!(telemetry.is_alive());
        telemetry.stream_lost(1);
        assert!(!telemetry.is_alive());
    }

    #[test]
    fn a_sound_wanted_while_the_stream_is_down_asks_for_a_new_one_once_a_second() {
        let telemetry = Arc::new(SharedAudioTelemetry::default());
        let (events, wakes) = channel();
        let link = StreamLink::new(Arc::clone(&telemetry), events);
        let waits = || wakes.try_iter().count();
        // Nothing open yet: the first ask goes, the burst after it does not.
        link.wake_if_down();
        link.wake_if_down();
        link.wake_if_down();
        assert_eq!(waits(), 1);
        // A stream that is open is not asked about.
        telemetry.stream_opened(1, 48_000, 96, 192, true);
        *link.last_wake.lock().unwrap() = None;
        link.wake_if_down();
        assert_eq!(waits(), 0);
        // The app coming back asks whether or not one is open.
        link.wake();
        assert_eq!(wakes.try_recv(), Ok(Event::Wake));
        assert_eq!(link.telemetry().sample_rate, 48_000);
    }

    #[test]
    fn the_low_latency_stream_is_used_when_it_opens() {
        let default_tried = Cell::new(false);
        let (output, how) = open_with(
            || Ok("fast"),
            || {
                default_tried.set(true);
                Ok("default")
            },
        )
        .unwrap();
        assert_eq!((output, how), ("fast", Opened::LowLatency));
        assert!(!default_tried.get());
    }

    #[test]
    fn the_default_stream_plays_when_the_low_latency_one_does_not_open() {
        let (output, how) = open_with(|| Err("no MMAP".to_owned()), || Ok("default")).unwrap();
        assert_eq!((output, how), ("default", Opened::Default));
    }

    #[test]
    fn when_nothing_opens_the_error_is_the_default_streams() {
        let result: Result<(&str, Opened), String> =
            open_with(|| Err("no MMAP".to_owned()), || Err("no device".to_owned()));
        assert_eq!(result.unwrap_err(), "no device");
    }
}
