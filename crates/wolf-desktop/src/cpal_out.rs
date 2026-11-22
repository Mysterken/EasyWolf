//! The desktop's low-latency output: a `cpal` stereo stream with a small fixed buffer, fed from a
//! `rodio` mixer through the feed the front ends share ([`wolf_host::native_audio::output`]).
//!
//! `cpal` streams are not handed between threads, and a lost one may not be replaced from inside its
//! own error callback, so a thread of its own owns every stream of the output. The callbacks only
//! report ([`Event::Lost`]); [`supervise`] drops the lost stream and, after a delay that grows with
//! each failure, opens the next one on whatever the default output device is then. The mixer, and so
//! every sound playing, goes on across the replacement: the headphones can be unplugged and plugged
//! in again, or the default device switched, without the game losing its sound.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rodio::mixer::{Mixer, mixer};
use wolf_host::native_audio::output::{MixerFeed, SharedAudioTelemetry, SharedFeed, StreamLink};
use wolf_host::native_audio::{channel_count, sample_rate as rodio_rate};
use wolf_host::reopen::{Backoff, Event, Reopening, StreamError, rate_note, supervise};

/// The buffer sizes, in frames, tried for the output stream, in order: about 21 ms at 48 kHz, the
/// smallest the callbacks keep up with everywhere, then half of it, then double. The device's
/// default can be 100 ms and more behind the game, which delays a menu sound by 50 to 200 ms.
const LOW_LATENCY_FRAMES: [u32; 3] = [1024, 512, 2048];

/// The variable that names a buffer size, in frames, to try first.
const BUFFER_VARIABLE: &str = "EASYWOLF_AUDIO_BUFFER";

/// The channel count the low-latency stream asks for.
const STEREO: u16 = 2;

/// A low-latency output: the mixer sinks play into, and what outlives its supervisor.
pub struct LowLatency {
    /// Where sounds are added.
    pub mixer: Mixer,
    /// The stream's figures, and the way to ask for a new one.
    pub link: StreamLink,
    /// The rate the mixer runs at: the device's default rate, which MIDI is synthesized at.
    pub rate: u32,
    /// Dropping it tells the supervisor to close the stream and end.
    _keep: Reopening,
}

/// The error the stream's own callback reported, as far as reopening goes. A device that is gone,
/// or a stream `cpal` says must be built again, ends the stream: any other error is an underrun or
/// a hiccup the stream goes on past.
fn lost_error(error: &cpal::Error) -> Option<StreamError> {
    match error.kind() {
        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
            Some(StreamError::Disconnected)
        }
        _ => None,
    }
}

/// Whether the stream's callback reported a hiccup in the sound (an underrun or a backend error),
/// not the stream following the default device to a new route, which plays on.
fn is_hiccup(error: &cpal::Error) -> bool {
    error.kind() != cpal::ErrorKind::DeviceChanged
}

/// The buffer size `value`, the content of [`BUFFER_VARIABLE`], asks for.
fn requested_buffer(value: Option<&str>) -> Option<u32> {
    value?.trim().parse().ok().filter(|&frames| frames > 0)
}

/// The buffer sizes to try, in order: `requested` first, then those of [`LOW_LATENCY_FRAMES`]; of
/// these, those within the range the device names, all of them when it names none.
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

/// A stream built on the default output device and not started yet.
struct Built {
    stream: cpal::Stream,
    sample_rate: u32,
    buffer_frames: u32,
}

/// Builds a stereo stream on the default output device at the device's sample rate, with the first
/// of [`low_latency_buffers`] it takes. Its data callback reads `feed`; its error callback tells
/// the supervisor when the stream `generation` is lost.
///
/// # Errors
///
/// There is no device, it names no usable format, or it refuses every size.
fn build(
    feed: &SharedFeed,
    events: &Sender<Event>,
    telemetry: &Arc<SharedAudioTelemetry>,
    generation: u64,
) -> Result<Built, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no output device")?;
    let default = device
        .default_output_config()
        .map_err(|error| error.to_string())?;
    let sample_rate = default.sample_rate();
    let supported = device
        .supported_output_configs()
        .map_err(|error| error.to_string())?
        .find(|range| {
            range.channels() == STEREO
                && range.sample_format() == default.sample_format()
                && (range.min_sample_rate()..=range.max_sample_rate()).contains(&sample_rate)
        })
        .ok_or("no stereo format at the device's rate")?
        .with_sample_rate(sample_rate);
    let requested = requested_buffer(std::env::var(BUFFER_VARIABLE).ok().as_deref());
    let mut last = "no buffer size fits".to_owned();
    for frames in low_latency_buffers(supported.buffer_size(), requested) {
        let config = cpal::StreamConfig {
            channels: STEREO,
            sample_rate,
            buffer_size: cpal::BufferSize::Fixed(frames),
        };
        let on_error = {
            let events = events.clone();
            let telemetry = Arc::clone(telemetry);
            move |error: cpal::Error| {
                log::warn!("audio stream {generation}: {error}");
                match lost_error(&error) {
                    Some(lost) => {
                        telemetry.stream_lost(generation);
                        // The supervisor is gone if the output was dropped.
                        let _ = events.send(Event::Lost {
                            generation,
                            error: lost,
                        });
                    }
                    None if is_hiccup(&error) => telemetry.note_xrun(),
                    None => {}
                }
            }
        };
        match build_stream(&device, config, supported.sample_format(), feed, on_error) {
            Ok(stream) => {
                return Ok(Built {
                    stream,
                    sample_rate,
                    buffer_frames: frames,
                });
            }
            Err(error) => {
                log::debug!("audio: a {frames}-frame buffer is refused: {error}");
                last = error.to_string();
            }
        }
    }
    Err(last)
}

/// An output stream on `device` that plays what `feed` reads, converted to the device's sample
/// format (the common ones; another is refused).
fn build_stream(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    format: cpal::SampleFormat,
    feed: &SharedFeed,
    on_error: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, cpal::Error> {
    match format {
        cpal::SampleFormat::F32 => stream_of::<f32>(device, config, feed, on_error),
        cpal::SampleFormat::I16 => stream_of::<i16>(device, config, feed, on_error),
        cpal::SampleFormat::U16 => stream_of::<u16>(device, config, feed, on_error),
        _ => Err(cpal::Error::new(cpal::ErrorKind::UnsupportedConfig)),
    }
}

fn stream_of<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    feed: &SharedFeed,
    on_error: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let feed = feed.clone();
    // Grown to the callback's size once, then reused: the callback allocates nothing after that.
    let mut scratch: Vec<f32> = Vec::new();
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            scratch.resize(data.len(), 0.0);
            feed.fill_interleaved(&mut scratch);
            for (out, sample) in data.iter_mut().zip(&scratch) {
                *out = T::from_sample(*sample);
            }
        },
        on_error,
        None,
    )
}

/// Starts `built` and says how it came out.
fn start(
    built: Built,
    feed: &SharedFeed,
    telemetry: &SharedAudioTelemetry,
    generation: u64,
    what: &str,
) -> Result<cpal::Stream, String> {
    // Before the first callback, so that no frame of the new stream is read at the old rate.
    feed.set_stream_rate(built.sample_rate);
    built.stream.play().map_err(|error| error.to_string())?;
    telemetry.stream_opened(
        generation,
        built.sample_rate,
        built.buffer_frames,
        built.buffer_frames,
        true,
    );
    log::info!(
        "{what}: {}-frame buffer at {} Hz",
        built.buffer_frames,
        built.sample_rate
    );
    Ok(built.stream)
}

/// Opens the low-latency stream on the default device, kept alive by a thread of its own. `None`
/// when there is no device or it takes none of the sizes: the caller then plays through `rodio`'s
/// default stream, which has no supervisor.
pub fn open() -> Option<LowLatency> {
    let (feed, mixer_in) = MixerFeed::new();
    let feed = SharedFeed::new(feed);
    let telemetry = Arc::new(SharedAudioTelemetry::default());
    let (events, incoming) = channel();
    let (ready, opened) = channel();
    let thread_events = events.clone();
    let thread_telemetry = Arc::clone(&telemetry);
    std::thread::Builder::new()
        .name("audio-stream".to_owned())
        .spawn(move || {
            let telemetry = thread_telemetry;
            let first = build(&feed, &thread_events, &telemetry, 0).and_then(|built| {
                let rate = built.sample_rate;
                let (controller, source) = mixer(channel_count(STEREO), rodio_rate(rate));
                // Sent before the stream starts: the callback finds the mixer at once.
                mixer_in
                    .send(source)
                    .map_err(|_| "the callback is gone".to_owned())?;
                let stream = start(built, &feed, &telemetry, 0, "audio stream")?;
                Ok((stream, controller, rate))
            });
            let (stream, controller, rate) = match first {
                Ok(first) => first,
                Err(reason) => {
                    log::debug!("low-latency audio did not open: {reason}");
                    let _ = ready.send(None);
                    return;
                }
            };
            if ready.send(Some((controller, rate))).is_err() {
                return;
            }
            let reopen = |generation: u64| {
                let built = build(&feed, &thread_events, &telemetry, generation)?;
                let got = built.sample_rate;
                let stream = start(
                    built,
                    &feed,
                    &telemetry,
                    generation,
                    "audio stream reopened",
                )?;
                telemetry.note_reopen();
                let (level, note) = rate_note(rate, got);
                log::log!(level, "{note}");
                Ok(stream)
            };
            supervise(&incoming, &mut Backoff::new(), stream, reopen);
        })
        .ok()?;
    let (mixer, rate) = opened.recv().ok()??;
    Some(LowLatency {
        mixer,
        rate,
        link: StreamLink::new(telemetry, events.clone()),
        _keep: Reopening::new(events),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn only_a_device_that_is_gone_or_a_stream_to_rebuild_ends_a_stream() {
        let error = cpal::Error::new;
        for kind in [
            cpal::ErrorKind::DeviceNotAvailable,
            cpal::ErrorKind::StreamInvalidated,
        ] {
            assert_eq!(lost_error(&error(kind)), Some(StreamError::Disconnected));
            assert!(lost_error(&error(kind)).is_some_and(StreamError::reopens));
        }
        let hiccup = cpal::Error::with_message(cpal::ErrorKind::Other, "xrun");
        assert_eq!(lost_error(&hiccup), None);
        assert_eq!(lost_error(&error(cpal::ErrorKind::Xrun)), None);
        assert!(is_hiccup(&hiccup) && is_hiccup(&error(cpal::ErrorKind::Xrun)));
        // A stream that followed the default device to a new route plays on, unharmed.
        let rerouted = error(cpal::ErrorKind::DeviceChanged);
        assert_eq!(lost_error(&rerouted), None);
        assert!(!is_hiccup(&rerouted));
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
}
