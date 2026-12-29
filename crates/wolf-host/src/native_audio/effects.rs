//! A sound effect on its way to the output: decoded whole beforehand, or, for a long one on a
//! device short of memory, decoded from its file's bytes as it plays.

use std::cell::OnceCell;
use std::io::Cursor;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rodio::{ChannelCount, Decoder, SampleRate, Source};

use super::sources::{DecodedSound, PcmSource, SoundBytes, channel_count, sample_rate};

/// A file of no known length is taken for a long one past this many bytes.
const UNMEASURED_LONG: usize = 128 << 10;

/// A sound effect ready to be played.
pub enum EffectSource {
    /// Samples decoded beforehand.
    Decoded(PcmSource),
    /// A file decoded as it is played.
    Streamed(Box<StreamedSource>),
}

/// A long effect, as it is kept: its file, and once it has been played, its beginning decoded.
#[derive(Clone)]
pub(super) struct Long {
    pub(super) bytes: SoundBytes,
    channels: u16,
    rate: u32,
    head: Arc<OnceLock<Arc<[f32]>>>,
}

impl Long {
    pub(super) fn new(bytes: SoundBytes, channels: u16, rate: u32) -> Self {
        Self {
            bytes,
            channels,
            rate,
            head: Arc::default(),
        }
    }

    /// The samples of the beginning that is kept: half a second, in whole frames.
    fn head_len(&self) -> usize {
        (self.rate / 2) as usize * usize::from(self.channels)
    }

    /// What it takes in memory, its beginning counted before it is decoded.
    pub(super) fn size(&self) -> usize {
        self.bytes.len() + self.head_len() * size_of::<f32>()
    }
}

/// What the opener hands to the source that waits for it.
struct Opened {
    head: Arc<[f32]>,
    /// The decoder, standing after `head`.
    rest: Decoder<Cursor<SoundBytes>>,
}

/// A long effect for the opener to open.
struct Opening {
    long: Long,
    source: Sender<Opened>,
}

enum Job {
    Open(Opening),
    /// Answered once every job sent before it is done.
    Barrier(Sender<()>),
}

impl Job {
    fn run(self) {
        match self {
            Self::Open(Opening { long, source }) => {
                let mut rest = match open(Arc::clone(&long.bytes)) {
                    Ok(rest) => rest,
                    Err(error) => {
                        log::warn!("a long sound effect cannot be decoded: {error}");
                        return;
                    }
                };
                let head = if let Some(head) = long.head.get() {
                    // Decoded again and dropped: a seek need not land on the exact sample.
                    rest.by_ref().take(head.len()).for_each(drop);
                    Arc::clone(head)
                } else {
                    let head: Vec<f32> = rest.by_ref().take(long.head_len()).collect();
                    Arc::clone(long.head.get_or_init(|| head.into()))
                };
                // Nobody listens when the sound was stopped meanwhile.
                let _ = source.send(Opened { head, rest });
            }
            Self::Barrier(done) => {
                let _ = done.send(());
            }
        }
    }
}

/// The decoder of the file `bytes`.
pub(super) fn open(
    bytes: SoundBytes,
) -> Result<Decoder<Cursor<SoundBytes>>, rodio::decoder::DecoderError> {
    #[cfg(test)]
    tests::OPENED_HERE.set(tests::OPENED_HERE.get() + 1);
    Decoder::new(Cursor::new(bytes))
}

/// The thread that opens long effects, so that playing one holds up nothing. Started by the first
/// long effect; it ends when this is dropped.
#[derive(Default)]
pub(super) struct Opener(OnceCell<Option<Sender<Job>>>);

impl Opener {
    fn send(&self, job: Job) {
        let jobs = self.0.get_or_init(|| {
            let (jobs, waiting) = channel::<Job>();
            std::thread::Builder::new()
                .name("sound-opener".to_owned())
                .spawn(move || waiting.into_iter().for_each(Job::run))
                .map_err(|error| log::warn!("long sound effects open as they play: {error}"))
                .ok()
                .map(|_| jobs)
        });
        match jobs {
            Some(jobs) => {
                if let Err(unsent) = jobs.send(job) {
                    unsent.0.run();
                }
            }
            None => job.run(),
        }
    }

    /// The source of `long`: it starts from the kept beginning, when there is one, while the file
    /// is opened elsewhere.
    pub(super) fn play(&self, long: &Long) -> StreamedSource {
        let (source, opening) = channel();
        let played = StreamedSource {
            head: long.head.get().map(Arc::clone),
            pos: 0,
            silence: 0,
            rest: None,
            opening,
            channels: channel_count(long.channels),
            sample_rate: sample_rate(long.rate),
        };
        self.send(Job::Open(Opening {
            long: long.clone(),
            source,
        }));
        played
    }

    /// Waits until every effect played so far has been opened.
    pub(super) fn wait(&self) {
        if self.0.get().is_some() {
            let (done, waiting) = channel();
            self.send(Job::Barrier(done));
            let _ = waiting.recv();
        }
    }
}

/// A sound effect's file, decoded as it is played: the kept beginning, then the decoder the
/// opener hands over. Its samples are those of the whole file decoded beforehand. Until they can
/// be had (the first play, or an opening slower than the kept beginning) it gives whole frames of
/// silence, and loses no sample.
pub struct StreamedSource {
    head: Option<Arc<[f32]>>,
    pos: usize,
    /// Samples left of the silent frame being given.
    silence: u16,
    rest: Option<Decoder<Cursor<SoundBytes>>>,
    opening: Receiver<Opened>,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl Iterator for StreamedSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        loop {
            if let Some(sample) = self.head.as_ref().and_then(|head| head.get(self.pos)) {
                self.pos += 1;
                return Some(*sample);
            }
            if self.silence > 0 {
                self.silence -= 1;
                return Some(0.0);
            }
            if let Some(rest) = &mut self.rest {
                return rest.next();
            }
            match self.opening.try_recv() {
                Ok(Opened { head, rest }) => {
                    self.head.get_or_insert(head);
                    self.rest = Some(rest);
                }
                Err(TryRecvError::Empty) => self.silence = self.channels.get(),
                // The file could not be decoded.
                Err(TryRecvError::Disconnected) => return None,
            }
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
            Self::Streamed(source) => source.next(),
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
pub(super) mod tests {
    use super::*;

    thread_local! {
        /// Decoders opened on this thread.
        pub(crate) static OPENED_HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    use super::super::library::{SoundFiles, SoundLibrary};

    const RATE: u32 = 8_000;
    /// The samples of the kept beginning: half a second of stereo.
    const HEAD: usize = RATE as usize;

    /// Two seconds of a stereo ramp whose samples all differ from their neighbours.
    fn wav() -> Vec<u8> {
        let data = RATE * 2 * 4;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + data).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend([1, 0, 2, 0]);
        bytes.extend(RATE.to_le_bytes());
        bytes.extend((RATE * 4).to_le_bytes());
        bytes.extend([4, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend(data.to_le_bytes());
        for n in 1..=RATE * 4 {
            bytes.extend(u16::try_from(n % 30_011).unwrap().to_le_bytes());
        }
        bytes
    }

    struct Files;

    impl SoundFiles for Files {
        fn candidates(&self, relative: &str, _: &str) -> Vec<String> {
            vec![relative.to_owned()]
        }

        fn read(&self, _: &str) -> Result<Vec<u8>, String> {
            Ok(wav())
        }
    }

    fn whole() -> Vec<f32> {
        open(wav().into()).unwrap().collect()
    }

    #[test]
    fn playing_a_long_effect_opens_no_decoder_on_the_calling_thread() {
        let whole = whole();
        let mut library = SoundLibrary::new(Files);
        library.set_stream_over(Some(0));
        let before = OPENED_HERE.get();
        for play in ["the first play", "a replay"] {
            let effect = library.effect("SE/long.wav", "SE").unwrap();
            assert_eq!(OPENED_HERE.get(), before, "{play} opened a decoder");
            library.wait_for_effects();
            assert_eq!(effect.collect::<Vec<_>>(), whole, "{play}");
        }
    }

    /// A source whose opening the test holds back, and the end to hand it over with.
    fn held(head: Option<Arc<[f32]>>) -> (StreamedSource, Sender<Opened>) {
        let (opener, opening) = channel();
        let source = StreamedSource {
            head,
            pos: 0,
            silence: 0,
            rest: None,
            opening,
            channels: channel_count(2),
            sample_rate: sample_rate(RATE),
        };
        (source, opener)
    }

    fn opened(head: &Arc<[f32]>) -> Opened {
        let mut rest = open(wav().into()).unwrap();
        rest.by_ref().take(head.len()).for_each(drop);
        Opened {
            head: Arc::clone(head),
            rest,
        }
    }

    #[test]
    fn an_opening_slower_than_the_kept_beginning_loses_no_sample() {
        let whole = whole();
        let head: Arc<[f32]> = whole[..HEAD].into();
        for kept in [Some(Arc::clone(&head)), None] {
            let known = kept.as_ref().map_or(0, |head| head.len());
            let (mut source, opener) = held(kept);
            let mut heard: Vec<f32> = source.by_ref().take(known + 7).collect();
            assert!(opener.send(opened(&head)).is_ok());
            heard.extend(source);
            // What is heard before the file is open: the beginning, then whole silent frames.
            assert_eq!(heard[..known], whole[..known]);
            assert_eq!(heard[known..known + 8], [0.0; 8]);
            assert_eq!(heard[known + 8..], whole[known..]);
        }
    }

    #[test]
    fn a_file_that_cannot_be_opened_ends_the_effect() {
        let (mut source, opener) = held(None);
        drop(opener);
        assert_eq!(source.next(), None);
    }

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
