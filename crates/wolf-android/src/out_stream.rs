// crates/wolf-android/src/out_stream.rs
//! The audio output the sinks of [`crate::audio`] play into.
//!
//! `rodio`'s own stream (`OutputStream::try_default`, over `cpal`) asks the device for nothing: on
//! Android that is a deep-buffer track, 100 ms and more behind the game. `cpal` 0.15's Oboe backend
//! cannot ask for anything else (its fixed buffer size sets the buffer capacity only, and the
//! performance mode is never set), so on Android the stream is opened with Oboe directly, for
//! low latency, and fed from a `rodio` mixer exactly as `rodio` feeds its own. If that stream does
//! not open, the default one plays instead.

use std::any::Any;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use rodio::dynamic_mixer::{DynamicMixer, DynamicMixerController};
use rodio::{OutputStream, OutputStreamHandle, PlayError, Sink};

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
            Self::Default(handle) => Sink::try_new(handle),
            Self::Direct(mixer) => {
                let (sink, queue) = Sink::new_idle();
                mixer.add(queue);
                Ok(sink)
            }
        }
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
    oboe_out::open()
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
}

#[cfg(target_os = "android")]
mod oboe_out {
    use super::{MixerFeed, Mixing, Opened, Output, buffer_frames};

    use oboe::{
        AudioOutputCallback, AudioOutputStreamSafe, AudioStream, AudioStreamAsync, AudioStreamBase,
        AudioStreamBuilder, AudioStreamSafe, ContentType, DataCallbackResult, Error,
        Output as OboeOutput, PerformanceMode, SharingMode, Stereo, Usage,
    };
    use rodio::dynamic_mixer;

    /// Oboe's callback: it reads the mixer.
    struct Callback {
        feed: MixerFeed,
    }

    impl AudioOutputCallback for Callback {
        type FrameType = (f32, Stereo);

        fn on_error_before_close(&mut self, _stream: &mut dyn AudioOutputStreamSafe, error: Error) {
            log::warn!("audio stream: {error}");
        }

        fn on_error_after_close(&mut self, _stream: &mut dyn AudioOutputStreamSafe, error: Error) {
            log::warn!("audio stream closed: {error}");
        }

        fn on_audio_ready(
            &mut self,
            _stream: &mut dyn AudioOutputStreamSafe,
            frames: &mut [(f32, f32)],
        ) -> DataCallbackResult {
            self.feed.fill_frames(frames);
            DataCallbackResult::Continue
        }
    }

    /// A low-latency, shared, `f32` stereo stream at the device's own rate (so that nothing
    /// resamples it), the callback the size of a hardware burst.
    pub fn open() -> Result<Output, String> {
        let (feed, mixer_in) = MixerFeed::new();
        let mut stream: AudioStreamAsync<OboeOutput, Callback> = AudioStreamBuilder::default()
            .set_performance_mode(PerformanceMode::LowLatency)
            .set_sharing_mode(SharingMode::Shared)
            .set_usage(Usage::Game)
            .set_content_type(ContentType::Sonification)
            .set_output()
            .set_format::<f32>()
            .set_stereo()
            .set_callback(Callback { feed })
            .open_stream()
            .map_err(|error| error.to_string())?;
        let rate = stream.get_sample_rate();
        let burst = stream.get_frames_per_burst();
        let buffer = stream
            .set_buffer_size_in_frames(buffer_frames(burst))
            .map_err(|error| error.to_string())?;
        let rate = u32::try_from(rate).map_err(|_| format!("sample rate {rate}"))?;
        let (controller, mixer) = dynamic_mixer::mixer::<f32>(2, rate);
        // The stream is started after the mixer was sent: the callback finds it at once.
        mixer_in
            .send(mixer)
            .map_err(|_| "the callback is gone".to_owned())?;
        stream.start().map_err(|error| error.to_string())?;
        log::info!(
            "audio stream: {:?} {:?}, {:?}, {rate} Hz, burst {burst} frames, buffer {buffer} \
             frames, {} frames per callback, {:?}",
            stream.get_audio_api(),
            stream.get_performance_mode(),
            stream.get_sharing_mode(),
            stream.get_frames_per_callback(),
            stream.get_format(),
        );
        Ok(Output {
            mixing: Mixing::Direct(controller),
            opened: Opened::LowLatency,
            _stream: Box::new(stream),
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
