// crates/wolf-host/src/video/aac.rs
//! The AAC audio track of an `.mp4`, decoded whole to interleaved `f32` samples by symphonia's
//! pure-Rust MP4 demuxer and AAC decoder. A file without such a track, or one whose audio
//! cannot be decoded, simply has no audio: the video plays on in silence.

use std::io::Cursor;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Most samples (all channels together) kept of one track, so a huge file cannot exhaust memory.
const MAX_SAMPLES: usize = 1 << 26;

/// The audio track of a video, fully decoded.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedVideoAudio {
    /// Frames per second of each channel.
    pub sample_rate: u32,
    /// Number of interleaved channels.
    pub channels: u16,
    /// The samples, channel-interleaved, each in `-1.0..=1.0`.
    pub samples: Vec<f32>,
}

/// Decodes the first AAC (`mp4a`) track of the MP4 file in `bytes`; `None` when the file has no
/// decodable audio track.
pub(super) fn decode(bytes: &[u8]) -> Option<DecodedVideoAudio> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp4");
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let track_id = track.id;
    let params = track.codec_params.as_ref()?.audio()?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .ok()?;

    let mut audio: Option<DecodedVideoAudio> = None;
    let mut chunk: Vec<f32> = Vec::new();
    // The end of the stream, a track-list change or a read error all end the audio.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != track_id {
            continue;
        }
        let buffer = match decoder.decode(&packet) {
            Ok(buffer) => buffer,
            // A damaged packet costs its own samples only.
            Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
            Err(_) => break,
        };
        let rate = buffer.spec().rate();
        let channels = u16::try_from(buffer.spec().channels().count()).ok()?;
        let target = audio.get_or_insert_with(|| DecodedVideoAudio {
            sample_rate: rate,
            channels,
            samples: Vec::new(),
        });
        if (target.sample_rate, target.channels) != (rate, channels) {
            // The format changed mid-stream; the samples so far are what is kept.
            break;
        }
        chunk.resize(buffer.samples_interleaved(), 0.0);
        buffer.copy_to_slice_interleaved(&mut chunk);
        if target.samples.len() + chunk.len() > MAX_SAMPLES {
            break;
        }
        target.samples.extend_from_slice(&chunk);
    }
    audio.filter(|audio| !audio.samples.is_empty() && audio.channels > 0)
}
