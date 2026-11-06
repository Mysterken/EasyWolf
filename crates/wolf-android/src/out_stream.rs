// crates/wolf-android/src/out_stream.rs
//! The audio output the sinks of [`crate::audio`] play into.
//!
//! `rodio`'s own stream (`OutputStream::try_default`, over `cpal`) asks the device for nothing: on
//! Android that is a deep-buffer track, 100 ms and more behind the game. `cpal` 0.15's Oboe backend
//! cannot ask for anything else (its fixed buffer size sets the buffer capacity only, and the
//! performance mode is never set), so on Android the stream is opened with `AAudio` directly (the
//! NDK's `ndk::audio`), for low latency, and fed from a `rodio` mixer exactly as `rodio` feeds its
//! own. If that stream does
//! not open, the default one plays instead. If it is lost later (the device changed), it is
//! opened again with the same mixer: see [`crate::reopen`].

use std::any::Any;
use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, TryLockError};

use rodio::dynamic_mixer::{DynamicMixer, DynamicMixerController};
use rodio::queue::SourcesQueueOutput;
use rodio::source::SeekError;
use rodio::{OutputStream, OutputStreamHandle, PlayError, Sink, Source};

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
        }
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
    pub mixing: Mixing,
    pub opened: Opened,
    _stream: Box<dyn Any>,
}

/// Opens the output: the low-latency stream where there is one, else (or when it does not open)
/// the default stream, with one log line saying so.
///
/// # Errors
///
/// No stream opens.
pub fn open() -> Result<Output, String> {
    let (output, _) = open_with(open_low_latency, open_default)?;
    Ok(output)
}

fn open_default() -> Result<Output, String> {
    let (stream, handle) = OutputStream::try_default().map_err(|error| error.to_string())?;
    Ok(Output {
        mixing: Mixing::Default(handle),
        opened: Opened::Default,
        _stream: Box::new(stream),
    })
}

/// The low-latency stream, where this platform has one.
#[cfg(not(target_os = "android"))]
fn open_low_latency() -> Result<Output, String> {
    Err("no low-latency stream on this platform".to_owned())
}

#[cfg(target_os = "android")]
fn open_low_latency() -> Result<Output, String> {
    aaudio_out::open()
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
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn buffer_frames(burst: i32) -> i32 {
    let burst = burst.max(1);
    let bursts = (MIN_BUFFER_FRAMES + burst - 1) / burst;
    burst * bursts.max(2)
}

/// The least frames of the device buffer: about 5 ms at 48 kHz.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const MIN_BUFFER_FRAMES: i32 = 256;

/// What the device's callback reads: the samples of a mixer, which arrives after the stream
/// opened (its rate is the stream's, known only then). Until it does the callback plays silence.
pub struct MixerFeed {
    mixer: Option<DynamicMixer<f32>>,
    arriving: Receiver<DynamicMixer<f32>>,
}

impl MixerFeed {
    /// The feed, and where its mixer is sent.
    pub fn new() -> (Self, Sender<DynamicMixer<f32>>) {
        let (sender, arriving) = channel();
        let feed = Self {
            mixer: None,
            arriving,
        };
        (feed, sender)
    }

    /// Fills `frames` (left, right) with the next samples of the mixer; silence where it has no
    /// sound, and until it arrives. Takes no lock and allocates nothing once the mixer is there.
    pub fn fill_frames(&mut self, frames: &mut [(f32, f32)]) {
        if self.mixer.is_none() {
            match self.arriving.try_recv() {
                Ok(mixer) => self.mixer = Some(mixer),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
            }
        }
        let Some(mixer) = self.mixer.as_mut() else {
            frames.fill((0.0, 0.0));
            return;
        };
        for frame in frames {
            let left = mixer.next().unwrap_or(0.0);
            let right = mixer.next().unwrap_or(0.0);
            *frame = (left, right);
        }
    }

    /// [`fill_frames`](Self::fill_frames) for the interleaved `f32` samples a device hands over
    /// (left, right, left, right ...): the same samples, as a flat slice.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn fill_interleaved(&mut self, samples: &mut [f32]) {
        if self.mixer.is_none() {
            match self.arriving.try_recv() {
                Ok(mixer) => self.mixer = Some(mixer),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
            }
        }
        let Some(mixer) = self.mixer.as_mut() else {
            samples.fill(0.0);
            return;
        };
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
    pub fn new(feed: MixerFeed) -> Self {
        Self(Arc::new(Mutex::new(feed)))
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
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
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

#[cfg(target_os = "android")]
mod aaudio_out {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::mpsc::{Sender, channel};

    use super::{Mixing, Opened, Output, SharedFeed, buffer_frames};
    use crate::reopen::{
        Backoff, Event, RETRY_DELAYS, RateRequest, Reopening, StreamError, rate_note, rate_request,
        supervise,
    };

    use ndk::audio::{
        AudioCallbackResult, AudioDirection, AudioError, AudioFormat, AudioPerformanceMode,
        AudioSharingMode, AudioStream, AudioStreamBuilder,
    };
    use rodio::dynamic_mixer::{self, DynamicMixerController};

    /// Channels of the stream: stereo, which is what the mixer plays.
    const CHANNELS: usize = 2;

    impl From<AudioError> for StreamError {
        fn from(error: AudioError) -> Self {
            match error {
                AudioError::Disconnected => Self::Disconnected,
                AudioError::NoService => Self::ServiceDied,
                AudioError::InvalidHandle | AudioError::InvalidState => Self::Closed,
                AudioError::Internal | AudioError::Unavailable | AudioError::Timeout => {
                    Self::Broken
                }
                AudioError::IllegalArgument
                | AudioError::Unimplemented
                | AudioError::NoFreeHandles
                | AudioError::NoMemory
                | AudioError::Null
                | AudioError::WouldBlock
                | AudioError::InvalidFormat
                | AudioError::OutOfRange
                | AudioError::InvalidRate => Self::Refused,
                // `Base` and the codes a newer Android adds: not known to be refusals, so a new
                // stream is tried (the tries run out, see `RETRY_DELAYS`).
                _ => Self::Broken,
            }
        }
    }

    /// The samples `AAudio` asks for, as a slice. A callback that gets no frames or no buffer asks
    /// for nothing.
    #[allow(unsafe_code)] // AAudio hands the buffer over as a raw pointer; this is the only unsafe.
    fn output_samples<'a>(audio_data: *mut c_void, num_frames: i32) -> Option<&'a mut [f32]> {
        let frames = usize::try_from(num_frames)
            .ok()
            .filter(|&frames| frames > 0)?;
        if audio_data.is_null() {
            return None;
        }
        // SAFETY: the stream was opened as `f32` stereo, and for the length of the callback AAudio
        // owns `num_frames` frames of it, `CHANNELS` aligned `f32`s each, at `audio_data`, for the
        // callback alone to write; the slice does not outlive the callback.
        Some(unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<f32>(), frames * CHANNELS) })
    }

    /// A low-latency, shared, `f32` stereo stream. At the device's own rate (so that nothing
    /// resamples it) unless `rate` asks for another, which `AAudio` then converts to. Its data
    /// callback reads the mixer, and its error callback tells the thread that owns the streams when
    /// the stream is lost.
    fn open_stream(
        feed: &SharedFeed,
        events: &Sender<Event>,
        rate: RateRequest,
    ) -> Result<AudioStream, String> {
        let builder = AudioStreamBuilder::new()
            .map_err(|error| format!("builder: {error}"))?
            .direction(AudioDirection::Output)
            .performance_mode(AudioPerformanceMode::LowLatency)
            .sharing_mode(AudioSharingMode::Shared)
            .format(AudioFormat::PCM_Float)
            .channel_count(2);
        let builder = match rate {
            RateRequest::Native => builder,
            RateRequest::Converted(hz) => {
                let hz = i32::try_from(hz).map_err(|_| format!("sample rate {hz}"))?;
                builder.sample_rate(hz)
            }
        };
        let feed = feed.clone();
        let events = events.clone();
        builder
            .data_callback(Box::new(move |_stream, audio_data, num_frames| {
                if let Some(samples) = output_samples(audio_data, num_frames) {
                    feed.fill_interleaved(samples);
                }
                AudioCallbackResult::Continue
            }))
            // The stream may not be stopped, closed or reopened from here: the thread that owns
            // the streams does it.
            .error_callback(Box::new(move |_stream, error| {
                log::warn!("audio stream: {error}");
                // The thread is gone if the output was dropped.
                let _ = events.send(Event::Lost(error.into()));
            }))
            .open_stream()
            .map_err(|error| error.to_string())
    }

    /// Sizes the buffer of `stream`, starts it, and says how it came out.
    fn start(stream: &mut AudioStream, what: &str) -> Result<(), String> {
        let burst = stream.frames_per_burst();
        let buffer = stream
            .set_buffer_size_in_frames(buffer_frames(burst))
            .map_err(|error| error.to_string())?;
        stream.request_start().map_err(|error| error.to_string())?;
        log::info!(
            "{what}: AAudio {:?}, {:?}, {} Hz, burst {burst} frames, buffer {buffer} frames, {:?} \
             frames per callback, {:?}",
            stream.performance_mode(),
            stream.sharing_mode(),
            stream.sample_rate(),
            stream.frames_per_data_callback(),
            stream.format(),
        );
        Ok(())
    }

    /// The first stream, its mixer (at the stream's rate) and the controller of that mixer.
    fn open_first(
        feed: &SharedFeed,
        mixer_in: &Sender<rodio::dynamic_mixer::DynamicMixer<f32>>,
        events: &Sender<Event>,
    ) -> Result<(AudioStream, Arc<DynamicMixerController<f32>>, u32), String> {
        let mut stream = open_stream(feed, events, rate_request(None))?;
        let rate = stream.sample_rate();
        let rate = u32::try_from(rate).map_err(|_| format!("sample rate {rate}"))?;
        let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, rate);
        // The stream is started after the mixer was sent: the callback finds it at once.
        mixer_in
            .send(mixer)
            .map_err(|_| "the callback is gone".to_owned())?;
        start(&mut stream, "audio stream")?;
        Ok((stream, controller, rate))
    }

    /// Opens the stream on a thread of its own, which keeps every stream of the output from then
    /// on: an `AAudio` stream is not handed between threads, and a lost one is replaced from
    /// there (see [`crate::reopen`]). The mixer, and so every sound playing, goes on across the
    /// replacement; its rate cannot change, so a stream of another rate is asked for the mixer's
    /// and converted by `AAudio`.
    pub fn open() -> Result<Output, String> {
        let (feed, mixer_in) = super::MixerFeed::new();
        let feed = SharedFeed::new(feed);
        let (events, incoming) = channel();
        let (ready, opened) = channel();
        let thread_events = events.clone();
        std::thread::Builder::new()
            .name("audio-stream".to_owned())
            .spawn(move || {
                let (stream, controller, rate) = match open_first(&feed, &mixer_in, &thread_events)
                {
                    Ok(first) => first,
                    Err(reason) => {
                        let _ = ready.send(Err(reason));
                        return;
                    }
                };
                if ready.send(Ok(controller)).is_err() {
                    return;
                }
                let reopen = || {
                    let mut stream = open_stream(&feed, &thread_events, rate_request(Some(rate)))?;
                    let got = stream.sample_rate();
                    start(&mut stream, "audio stream reopened")?;
                    let (level, note) = rate_note(rate, got);
                    log::log!(level, "{note}");
                    Ok(stream)
                };
                supervise(&incoming, &mut Backoff::new(&RETRY_DELAYS), stream, reopen);
            })
            .map_err(|error| error.to_string())?;
        let controller = opened
            .recv()
            .map_err(|_| "the audio thread ended".to_owned())??;
        Ok(Output {
            mixing: Mixing::Direct(controller),
            opened: Opened::LowLatency,
            _stream: Box::new(Reopening::new(events)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{DecodedSound, PcmSource};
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
        assert_eq!(buffer_frames(96), 288);
        assert_eq!(buffer_frames(192), 384);
        assert_eq!(buffer_frames(240), 480);
        assert_eq!(buffer_frames(128), 256);
        // Never less than two bursts, whatever the burst.
        assert_eq!(buffer_frames(256), 512);
        assert_eq!(buffer_frames(512), 1024);
        assert_eq!(buffer_frames(0), 256);
        assert_eq!(buffer_frames(-3), 256);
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
