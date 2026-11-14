//! Loop points a music file carries in its own tags.
//!
//! The editor's manual (`04ev_sound`, "hidden feature"): when a BGM or BGS
//! gives a loop start of 0, Game.exe reads the file's `LOOPSTART` tag, and
//! `LOOPLENGTH` for the length of the loop. In an Ogg file the tag must lie
//! in the first kilobyte; in an MP3 any text the tag block stores holds
//! `LOOPSTART=123456`. This module only reads the numbers and works out the
//! frames to loop between; a backend plays them ([`LoopedSamples`]).
//!
//! The unit of the numbers is not stated by the manual. An MP3's is
//! milliseconds, an Ogg's PCM samples (the Vorbis loop-tag convention). With a
//! `LOOPLENGTH` the loop ends at `start + length`, else at the end of the file.

use std::sync::Arc;

/// How much of an Ogg file the tags are read from.
const OGG_TAG_WINDOW: usize = 1024;
/// The size of an `ID3v2` header; its tag follows.
const ID3_HEADER: usize = 10;
/// The keys, lowercased, in the order they are tried.
const START_KEYS: [&[u8]; 2] = [b"loopstart=", b"loop_start="];
const LENGTH_KEYS: [&[u8]; 2] = [b"looplength=", b"loop_length="];

/// What a loop number counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopUnit {
    /// Loop positions count PCM samples.
    Samples,
    /// Loop positions count milliseconds.
    Milliseconds,
}

/// A file's loop numbers, in [`Self::unit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopTags {
    /// Where the loop restarts, in [`Self::unit`].
    pub start: u64,
    /// `None`: the loop runs to the end of the file.
    pub length: Option<u64>,
    /// What `start` and `length` count.
    pub unit: LoopUnit,
}

/// The loop tags of the file whose bytes are `bytes`: an Ogg file's (the
/// first kilobyte) or an MP3's `ID3v2` tag. `None` for another format, a file
/// without a `LOOPSTART` or one of 0 (no loop start).
pub fn loop_tags(bytes: &[u8]) -> Option<LoopTags> {
    let (text, unit) = if bytes.starts_with(b"OggS") {
        (
            tag_text(
                bytes
                    .split_at_checked(OGG_TAG_WINDOW)
                    .map_or(bytes, |(head, _)| head),
            ),
            LoopUnit::Samples,
        )
    } else if bytes.starts_with(b"ID3") {
        (tag_text(id3_tag(bytes)?), LoopUnit::Milliseconds)
    } else {
        return None;
    };
    let start = number_after(&text, &START_KEYS)?;
    (start > 0).then(|| LoopTags {
        start,
        length: number_after(&text, &LENGTH_KEYS).filter(|&length| length > 0),
        unit,
    })
}

/// The body of the `ID3v2` tag that opens `bytes`, cut to the file.
fn id3_tag(bytes: &[u8]) -> Option<&[u8]> {
    let size = bytes.get(6..ID3_HEADER)?;
    // Four 7-bit bytes.
    if size.iter().any(|&b| b & 0x80 != 0) {
        return None;
    }
    let size = size
        .iter()
        .fold(0_usize, |size, &b| (size << 7) | usize::from(b));
    let end = ID3_HEADER.saturating_add(size).min(bytes.len());
    bytes.get(ID3_HEADER..end)
}

/// `bytes` lowercased with the NULs taken out, so text stored as UTF-16
/// reads as ASCII.
fn tag_text(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .filter(|&&b| b != 0)
        .map(u8::to_ascii_lowercase)
        .collect()
}

/// The digits after the first of `keys` found in `text`.
fn number_after(text: &[u8], keys: &[&[u8]]) -> Option<u64> {
    keys.iter().find_map(|key| {
        let at = text.windows(key.len()).position(|window| window == *key)?;
        let digits: Vec<u8> = text
            .get(at..)?
            .strip_prefix(*key)?
            .iter()
            .copied()
            .take_while(u8::is_ascii_digit)
            .collect();
        std::str::from_utf8(&digits).ok()?.parse().ok()
    })
}

/// The frames `tags` loops between in a sound of `total_frames` at
/// `sample_rate`: `[start, end)`, the end cut to the sound. `None` when the
/// start is not before the end.
pub fn loop_region(
    tags: &LoopTags,
    sample_rate: u32,
    total_frames: usize,
) -> Option<(usize, usize)> {
    let frames = |value: u64| -> usize {
        let frames = match tags.unit {
            LoopUnit::Samples => value,
            LoopUnit::Milliseconds => value.saturating_mul(u64::from(sample_rate)) / 1000,
        };
        usize::try_from(frames).unwrap_or(usize::MAX)
    };
    let start = frames(tags.start);
    let end = tags
        .length
        .map_or(total_frames, |length| start.saturating_add(frames(length)))
        .min(total_frames);
    (start < end).then_some((start, end))
}

/// Decoded interleaved samples played once from the start, then forever
/// between the frames `[loop_start, loop_end)`.
#[derive(Debug, Clone)]
pub struct LoopedSamples {
    samples: Arc<[f32]>,
    loop_start: usize,
    loop_end: usize,
    position: usize,
}

impl LoopedSamples {
    /// `samples` of `channels` channels, looping over the frames
    /// `region` (see [`loop_region`]); `None` when `region` lies outside
    /// the samples or `channels` is 0.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`loop_start < loop_end <= samples.len() / channels` is checked above, so both \
                  products are at most `samples.len()`"
    )]
    pub fn new(samples: Arc<[f32]>, channels: u16, region: (usize, usize)) -> Option<Self> {
        let channels = usize::from(channels);
        let (loop_start, loop_end) = region;
        // `None` for 0 channels.
        let frames = samples.len().checked_div(channels)?;
        if loop_start >= loop_end || loop_end > frames {
            return None;
        }
        Some(Self {
            samples,
            loop_start: loop_start * channels,
            loop_end: loop_end * channels,
            position: 0,
        })
    }
}

impl Iterator for LoopedSamples {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.position >= self.loop_end {
            self.position = self.loop_start;
        }
        let sample = self.samples.get(self.position).copied();
        self.position = self.position.saturating_add(1);
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// An Ogg page header and a Vorbis comment holding `comments`.
    fn ogg(comments: &[&str]) -> Vec<u8> {
        let mut bytes = b"OggS\0\x02".to_vec();
        bytes.extend_from_slice(&[0; 20]);
        bytes.extend_from_slice(b"\x03vorbis");
        for comment in comments {
            bytes.extend_from_slice(&u32::try_from(comment.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(comment.as_bytes());
        }
        bytes
    }

    /// An ID3v2.3 tag holding `body`, then audio.
    fn id3(body: &[u8]) -> Vec<u8> {
        let size = body.len();
        let mut bytes = b"ID3\x03\0\0".to_vec();
        bytes.extend_from_slice(&[
            0,
            0,
            u8::try_from(size >> 7 & 0x7f).unwrap(),
            u8::try_from(size & 0x7f).unwrap(),
        ]);
        bytes.extend_from_slice(body);
        bytes.extend_from_slice(b"LOOPSTART=999 audio after the tag");
        bytes
    }

    fn samples(start: u64, length: Option<u64>) -> Option<LoopTags> {
        Some(LoopTags {
            start,
            length,
            unit: LoopUnit::Samples,
        })
    }

    #[test]
    fn an_ogg_comment_gives_the_loop_start_and_length() {
        let file = ogg(&["TITLE=Field", "LOOPSTART=44100", "LOOPLENGTH=88200"]);
        assert_eq!(loop_tags(&file), samples(44_100, Some(88_200)));
        // Keys read in any case, and with an underscore.
        let file = ogg(&["loop_start=10", "Loop_Length=20"]);
        assert_eq!(loop_tags(&file), samples(10, Some(20)));
        assert_eq!(loop_tags(&ogg(&["LoopStart=5"])), samples(5, None));
    }

    #[test]
    fn an_ogg_tag_past_the_first_kilobyte_is_not_read() {
        let mut file = ogg(&["TITLE=Field"]);
        file.resize(1030, b' ');
        file.extend_from_slice(b"LOOPSTART=7");
        assert_eq!(loop_tags(&file), None);
    }

    #[test]
    fn no_start_or_a_start_of_zero_is_no_loop() {
        assert_eq!(loop_tags(&ogg(&["LOOPLENGTH=100"])), None);
        assert_eq!(loop_tags(&ogg(&["LOOPSTART=0"])), None);
        assert_eq!(loop_tags(&ogg(&["LOOPSTART=abc"])), None);
        assert_eq!(loop_tags(b"RIFF....WAVE"), None, "another format");
        assert_eq!(loop_tags(&[]), None);
    }

    #[test]
    fn an_mp3_id3_tag_gives_a_start_in_milliseconds() {
        // A TXXX frame in UTF-16: `L\0O\0...`.
        let mut body = b"TXXX\0\0\0\x20\0\0\x01".to_vec();
        for c in "LoopStart=1500".encode_utf16() {
            body.extend_from_slice(&c.to_le_bytes());
        }
        assert_eq!(
            loop_tags(&id3(&body)),
            Some(LoopTags {
                start: 1500,
                length: None,
                unit: LoopUnit::Milliseconds,
            })
        );
        // A comment in Latin-1, with a length.
        let body = b"COMM\0\0\0\x20\0\0\0engLOOPSTART=250 LOOPLENGTH=900";
        let tags = loop_tags(&id3(body)).unwrap();
        assert_eq!((tags.start, tags.length), (250, Some(900)));
    }

    #[test]
    fn an_mp3_text_after_its_tag_is_not_read() {
        // `id3` ends the file with `LOOPSTART=999` outside the tag.
        assert_eq!(loop_tags(&id3(b"TIT2\0\0\0\x05\0\0\0Field")), None);
        // A damaged size does not read past the file.
        let mut file = b"ID3\x03\0\0\0\0\x7f\x7f".to_vec();
        file.extend_from_slice(b"LOOPSTART=12");
        assert_eq!(loop_tags(&file).map(|tags| tags.start), Some(12));
        assert_eq!(loop_tags(b"ID3\x03\0\0\x80\0\0\0"), None, "bad size bytes");
    }

    #[test]
    fn a_region_converts_its_unit_and_stays_inside_the_sound() {
        let tags = |start, length, unit| LoopTags {
            start,
            length,
            unit,
        };
        let (samples, ms) = (LoopUnit::Samples, LoopUnit::Milliseconds);
        assert_eq!(
            loop_region(&tags(100, None, samples), 44_100, 1000),
            Some((100, 1000))
        );
        assert_eq!(
            loop_region(&tags(100, Some(200), samples), 44_100, 1000),
            Some((100, 300))
        );
        // 1500 ms at 1000 Hz is frame 1500.
        assert_eq!(
            loop_region(&tags(1500, Some(2000), ms), 1000, 10_000),
            Some((1500, 3500))
        );
        // A length past the end is cut; a start at or past it is no loop.
        assert_eq!(
            loop_region(&tags(100, Some(5000), samples), 44_100, 1000),
            Some((100, 1000))
        );
        assert_eq!(loop_region(&tags(1000, None, samples), 44_100, 1000), None);
        assert_eq!(loop_region(&tags(5, None, samples), 44_100, 0), None);
    }

    #[test]
    fn looped_samples_play_through_once_then_repeat_the_loop() {
        // Stereo frames 0..5, looping over frames 2..4.
        let data: Arc<[f32]> = (0..10_u8).map(f32::from).collect::<Vec<_>>().into();
        let played: Vec<f32> = LoopedSamples::new(data, 2, (2, 4))
            .unwrap()
            .take(16)
            .collect();
        assert_eq!(
            played,
            [
                0., 1., 2., 3., 4., 5., 6., 7., // frames 0..4
                4., 5., 6., 7., 4., 5., 6., 7., // then 2..4 again
            ]
        );
    }

    #[test]
    fn a_region_outside_the_samples_makes_no_loop() {
        let data: Arc<[f32]> = vec![0.0; 8].into();
        assert!(LoopedSamples::new(Arc::clone(&data), 2, (0, 5)).is_none());
        assert!(LoopedSamples::new(Arc::clone(&data), 2, (3, 3)).is_none());
        assert!(LoopedSamples::new(Arc::clone(&data), 0, (0, 1)).is_none());
        assert!(LoopedSamples::new(data, 2, (0, 4)).is_some());
    }
}
