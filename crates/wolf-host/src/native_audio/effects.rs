//! A sound effect on its way to the output: decoded whole beforehand, or, for a long one on a
//! device short of memory, decoded from its file's bytes as it plays.

use std::io::Cursor;
use std::time::Duration;

use rodio::{ChannelCount, Decoder, SampleRate, Source};

use super::sources::{DecodedSound, PcmSource, SoundBytes};

/// A file of no known length is taken for a long one past this many bytes.
const UNMEASURED_LONG: usize = 128 << 10;

/// A sound effect ready to be played.
pub enum EffectSource {
    /// Samples decoded beforehand.
    Decoded(PcmSource),
    /// A file decoded as it is played.
    Streamed(Box<StreamedSource>),
}

/// A sound effect's file, decoded as it is played.
pub struct StreamedSource {
    decoder: Decoder<Cursor<SoundBytes>>,
    /// The format the file opens with, which the whole of a decoded copy is in too.
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl StreamedSource {
    pub(super) fn new(decoder: Decoder<Cursor<SoundBytes>>) -> Self {
        Self {
            channels: decoder.channels(),
            sample_rate: decoder.sample_rate(),
            decoder,
        }
    }
}

/// Whether the file `bytes`, of `channels` at `rate` Hz, decodes to more than `limit` bytes:
/// from the length its headers give, else from its size.
pub(super) fn is_long(bytes: &[u8], channels: u16, rate: u32, limit: usize) -> bool {
    let Some(millis) = crate::audio_length::duration_ms(bytes) else {
        return bytes.len() > UNMEASURED_LONG;
    };
    let per_second = u64::from(rate) * u64::from(channels) * size_of::<f32>() as u64;
    millis.saturating_mul(per_second) / 1000 > limit as u64
}

/// The whole of what `decoder` reads.
pub(super) fn decode_all(decoder: Decoder<Cursor<SoundBytes>>) -> DecodedSound {
    let (channels, sample_rate) = (decoder.channels().get(), decoder.sample_rate().get());
    let samples: Vec<f32> = decoder.collect();
    DecodedSound {
        channels,
        sample_rate,
        samples: samples.into(),
    }
}

impl Iterator for EffectSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        match self {
            Self::Decoded(source) => source.next(),
            Self::Streamed(source) => source.decoder.next(),
        }
    }
}

impl Source for EffectSource {
    /// The format never changes, so the span lasts until the sound ends: the mixer then treats
    /// a streamed sound exactly as a decoded one.
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        match self {
            Self::Decoded(source) => source.channels(),
            Self::Streamed(source) => source.channels,
        }
    }

    fn sample_rate(&self) -> SampleRate {
        match self {
            Self::Decoded(source) => source.sample_rate(),
            Self::Streamed(source) => source.sample_rate,
        }
    }

    fn total_duration(&self) -> Option<Duration> {
        match self {
            Self::Decoded(source) => source.total_duration(),
            Self::Streamed(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_no_known_length_is_long_by_its_size() {
        assert!(!is_long(&vec![0; UNMEASURED_LONG], 2, 44_100, 0));
        assert!(is_long(
            &vec![0; UNMEASURED_LONG + 1],
            2,
            44_100,
            usize::MAX
        ));
    }
}
