//! The sound sources every native front end plays through `rodio`: decoded sound effects, music
//! looped between its file's own tags, and the cache limits they share.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use rodio::{ChannelCount, Decoder, SampleRate, Source};
use wolf_core::audio_loop::{LoopedSamples, loop_region, loop_tags};

/// Sound effects kept in memory (decoded); the cache is emptied when it grows past this.
pub const SOUND_CACHE_LIMIT: usize = 64;

/// Encoded music files kept in memory; the cache is emptied when it grows past this. A track is
/// megabytes, where an effect is kilobytes, so far fewer are kept (a long session keeps 4 tracks,
/// 15 to 20 MB, not 64).
pub const BGM_CACHE_LIMIT: usize = 4;

/// Encoded file bytes, shared between plays.
pub type SoundBytes = Arc<[u8]>;

/// A sound effect decoded to PCM once, so each play only streams samples
/// (`Game.exe` preloads sounds into memory buffers too).
#[derive(Clone)]
pub struct DecodedSound {
    /// The number of interleaved channels.
    pub channels: u16,
    /// The sample rate, in Hz.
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
    /// Creates a source that plays `sound` from its start.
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
    /// The format never changes, so the span lasts until the sound ends.
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        channel_count(self.channels)
    }

    fn sample_rate(&self) -> SampleRate {
        sample_rate(self.sample_rate)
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
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        channel_count(self.channels)
    }

    fn sample_rate(&self) -> SampleRate {
        sample_rate(self.sample_rate)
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
    pub fn new(bytes: &SoundBytes) -> Option<Self> {
        let tags = loop_tags(bytes)?;
        let decoder = Decoder::new(Cursor::new(Arc::clone(bytes))).ok()?;
        let (channels, sample_rate) = (decoder.channels().get(), decoder.sample_rate().get());
        let samples: Arc<[f32]> = decoder.collect::<Vec<f32>>().into();
        let frames = samples.len() / usize::from(channels.max(1));
        let region = loop_region(&tags, sample_rate, frames)?;
        Some(Self {
            samples: LoopedSamples::new(samples, channels, region)?,
            channels,
            sample_rate,
        })
    }
}

/// `channels` as `rodio` counts them: at least one.
pub fn channel_count(channels: u16) -> ChannelCount {
    ChannelCount::new(channels).unwrap_or(ChannelCount::MIN)
}

/// `rate` Hz as `rodio` gives a rate: at least 1 Hz.
pub fn sample_rate(rate: u32) -> SampleRate {
    SampleRate::new(rate).unwrap_or(SampleRate::MIN)
}

/// Whether `file` names a Standard MIDI File, by its extension.
pub fn is_midi(file: &str) -> bool {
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
