//! The audio output the sinks of [`crate::audio`] play into.
//!
//! `rodio`'s own stream (`DeviceSinkBuilder::open_default_sink`, over `cpal`) asks the device for
//! no performance mode: on Android that is a deep-buffer track, 100 ms and more behind the game.
//! `cpal`'s `AAudio` backend sets the low-latency mode only when built with its `realtime` feature,
//! and offers neither the MMAP path nor the device's burst size, so on Android the stream is opened
//! with `AAudio` directly (the NDK's `ndk::audio`), for low latency, and fed from a `rodio` mixer
//! exactly as `rodio` feeds its own. If that stream does not open, the default one plays instead. If it is lost later (the
//! device changed), it is opened again with the same mixer: see [`crate::reopen`]. The mixer, the
//! feed and the telemetry are shared with the other front ends ([`wolf_host::native_audio::output`]).

pub use wolf_host::native_audio::output::*;

/// Opens the output: the low-latency stream where there is one, else (or when it does not open)
/// the default stream, with one log line saying so.
///
/// # Errors
///
/// No stream opens.
pub fn open() -> Result<Output, String> {
    wolf_host::native_audio::output::open(open_low_latency)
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

#[cfg(target_os = "android")]
mod aaudio_out {
    use std::sync::Arc;
    use std::sync::mpsc::{Sender, channel};

    use super::{
        Mixing, Opened, Output, SharedAudioTelemetry, SharedFeed, StreamLink, buffer_frames,
        hardware_latency_us,
    };
    use crate::aaudio_raw::{self, Stream, StreamRef};
    use crate::reopen::{Backoff, Event, Reopening, rate_note, supervise};

    use rodio::mixer::{Mixer, MixerSource, mixer};
    use wolf_host::native_audio::{channel_count, sample_rate};

    /// Callbacks between two readings of the stream's counters and timestamps: the readings are
    /// system calls, and a callback is 2 to 10 ms.
    const MEASURE_EVERY: u32 = 16;

    /// Reads the underruns and the presentation timestamp of `stream` into `telemetry`.
    fn measure(stream: &StreamRef<'_>, telemetry: &SharedAudioTelemetry) {
        telemetry.set_xruns(u32::try_from(stream.x_run_count()).unwrap_or(0));
        let rate = u32::try_from(stream.sample_rate()).unwrap_or(0);
        let latency = stream.timestamp().and_then(|(position, at)| {
            hardware_latency_us(
                position,
                at,
                stream.frames_written(),
                aaudio_raw::monotonic_ns()?,
                rate,
            )
        });
        if let Some(latency) = latency {
            telemetry.note_latency_us(latency);
        }
    }

    /// A low-latency, shared, `f32` stereo stream for the sound of a game, at the device's own
    /// rate (so that nothing in the system resamples it: the feed does where it must). Its data
    /// callback reads the mixer, and its error callback tells the thread that owns the streams
    /// when the stream `generation` is lost.
    fn open_stream(
        feed: &SharedFeed,
        events: &Sender<Event>,
        telemetry: &Arc<SharedAudioTelemetry>,
        generation: u64,
    ) -> Result<Stream, String> {
        let feed = feed.clone();
        let events = events.clone();
        let measured = Arc::clone(telemetry);
        let lost = Arc::clone(telemetry);
        let mut callbacks = 0_u32;
        aaudio_raw::open(
            Box::new(move |stream, samples| {
                feed.fill_interleaved(samples);
                callbacks = callbacks.wrapping_add(1);
                if callbacks.is_multiple_of(MEASURE_EVERY) {
                    measure(stream, &measured);
                }
            }),
            // The stream may not be stopped, closed or reopened from here: the thread that owns
            // the streams does it.
            Box::new(move |code| {
                log::warn!("audio stream {generation}: {code}");
                lost.stream_lost(generation);
                // The thread is gone if the output was dropped.
                let _ = events.send(Event::Lost {
                    generation,
                    error: code.error(),
                });
            }),
        )
    }

    /// Feeds `stream` from `feed` at the stream's rate, sizes its buffer, starts it, and says how
    /// it came out. Returns the rate the stream runs at.
    fn start(
        stream: &mut Stream,
        feed: &SharedFeed,
        telemetry: &SharedAudioTelemetry,
        generation: u64,
        what: &str,
    ) -> Result<u32, String> {
        let view = stream.view();
        let rate = view.sample_rate();
        let rate = u32::try_from(rate).map_err(|_| format!("sample rate {rate}"))?;
        let burst = view.frames_per_burst();
        let low_latency = view.is_low_latency();
        // Before the first callback, so that no frame of the new stream is read at the old rate.
        feed.set_stream_rate(rate);
        let buffer = stream
            .set_buffer_size_in_frames(buffer_frames(burst))
            .map_err(|code| code.to_string())?;
        stream.request_start().map_err(|code| code.to_string())?;
        telemetry.stream_opened(
            generation,
            rate,
            u32::try_from(burst).unwrap_or(0),
            u32::try_from(buffer).unwrap_or(0),
            low_latency,
        );
        log::info!(
            "{what}: AAudio {} (game usage), {} Hz, burst {burst} frames, buffer {buffer} frames, \
             {} frames per callback, shared: {}",
            if low_latency {
                "LowLatency"
            } else {
                "not low latency"
            },
            rate,
            stream.frames_per_data_callback(),
            stream.shared(),
        );
        Ok(rate)
    }

    /// The first stream (generation 0), its mixer (at the stream's rate) and the controller of that
    /// mixer.
    fn open_first(
        feed: &SharedFeed,
        mixer_in: &Sender<MixerSource>,
        events: &Sender<Event>,
        telemetry: &Arc<SharedAudioTelemetry>,
    ) -> Result<(Stream, Mixer, u32), String> {
        let mut stream = open_stream(feed, events, telemetry, 0)?;
        let rate = stream.view().sample_rate();
        let rate = u32::try_from(rate).map_err(|_| format!("sample rate {rate}"))?;
        let (controller, mixer) = mixer(channel_count(2), sample_rate(rate));
        // The stream is started after the mixer was sent: the callback finds it at once.
        mixer_in
            .send(mixer)
            .map_err(|_| "the callback is gone".to_owned())?;
        start(&mut stream, feed, telemetry, 0, "audio stream")?;
        Ok((stream, controller, rate))
    }

    /// Opens the stream on a thread of its own, which keeps every stream of the output from then
    /// on: an `AAudio` stream is not handed between threads, and a lost one is replaced from
    /// there (see [`crate::reopen`]). The mixer, and so every sound playing, goes on across the
    /// replacement. Its rate cannot change, so a stream that opens at another rate (a Bluetooth
    /// route that negotiated 44.1 kHz where the speaker ran at 48) is fed through the feed's
    /// resampler instead of being asked for the mixer's.
    pub fn open() -> Result<Output, String> {
        let (feed, mixer_in) = super::MixerFeed::new();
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
                let (stream, controller, rate) =
                    match open_first(&feed, &mixer_in, &thread_events, &telemetry) {
                        Ok(first) => first,
                        Err(reason) => {
                            let _ = ready.send(Err(reason));
                            return;
                        }
                    };
                if ready.send(Ok((controller, rate))).is_err() {
                    return;
                }
                let reopen = |generation: u64| {
                    let mut stream = open_stream(&feed, &thread_events, &telemetry, generation)?;
                    let got = start(
                        &mut stream,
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
            .map_err(|error| error.to_string())?;
        let (controller, rate) = opened
            .recv()
            .map_err(|_| "the audio thread ended".to_owned())??;
        let link = StreamLink::new(telemetry, events.clone());
        Ok(Output::new(
            Mixing::Supervised {
                mixer: controller,
                link: link.clone(),
            },
            Opened::LowLatency,
            Some(link),
            Box::new(Reopening::new(events)),
        )
        .with_mixer_rate(rate))
    }
}
