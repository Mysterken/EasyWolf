// crates/wolf-host/src/video/player.rs
//! Playback of a video by the engine's frame clock.

use super::Video;

/// The engine's frames per second; a video advances by one of them per tick.
const TICKS_PER_SECOND: u128 = 60;

/// The presentation sequence number the engine clock stands at after `ticks`
/// engine frames of a video running `fps_num / fps_den` frames per second: it
/// counts up without bound, also across the loops of a repeating video.
pub(crate) fn clock_seq(ticks: u64, fps_num: u32, fps_den: u32) -> u64 {
    let seq =
        u128::from(ticks) * u128::from(fps_num) / (TICKS_PER_SECOND * u128::from(fps_den.max(1)));
    u64::try_from(seq).unwrap_or(u64::MAX)
}

/// The stream frame the sequence number `seq` shows in a video of `frames`
/// frames: it wraps when `looping` and otherwise holds the last frame.
pub(crate) fn seq_to_frame(seq: u64, frames: usize, looping: bool) -> usize {
    let seq = usize::try_from(seq).unwrap_or(usize::MAX);
    if looping {
        seq % frames
    } else {
        seq.min(frames - 1)
    }
}

/// The playback position and the length of a video of `duration` milliseconds
/// after `ticks` engine frames, in milliseconds.
pub(crate) fn timing_ms(ticks: u64, duration: u64, looping: bool) -> (i32, i32) {
    let elapsed = u64::try_from(u128::from(ticks) * 1000 / TICKS_PER_SECOND).unwrap_or(u64::MAX);
    let position = if looping && duration > 0 {
        elapsed % duration
    } else {
        elapsed.min(duration)
    };
    (
        i32::try_from(position).unwrap_or(i32::MAX),
        i32::try_from(duration).unwrap_or(i32::MAX),
    )
}

/// A video playing from its first frame, one engine frame per [`Self::advance`].
pub struct VideoPlayer {
    video: Video,
    looping: bool,
    /// Engine frames elapsed since the video started.
    ticks: u64,
    /// The video frame the decoder shows.
    shown: usize,
}

impl VideoPlayer {
    /// Starts `video` at its first frame; it repeats when `looping`, and
    /// otherwise holds its last frame.
    pub fn new(mut video: Video, looping: bool) -> Self {
        video.seek(0);
        Self {
            video,
            looping,
            ticks: 0,
            shown: 0,
        }
    }

    /// Width and height of the picture, in pixels.
    pub fn size(&self) -> (u32, u32) {
        let info = self.video.info();
        (info.width, info.height)
    }

    /// The video frame the clock stands at.
    fn target_frame(&self) -> usize {
        let info = self.video.info();
        let seq = clock_seq(self.ticks, info.fps_num, info.fps_den);
        seq_to_frame(seq, self.video.frame_count(), self.looping)
    }

    /// Moves the clock on by one engine frame; whether the picture changed.
    pub fn advance(&mut self) -> bool {
        self.ticks = self.ticks.saturating_add(1);
        let target = self.target_frame();
        if target == self.shown {
            return false;
        }
        self.video.seek(target);
        self.shown = target;
        true
    }

    /// The picture now shown, top-down RGBA bytes; `None` while no frame of
    /// the video could be decoded.
    pub fn rgba(&mut self) -> Option<&[u8]> {
        self.video.rgba()
    }

    /// The playback position and the length of the video, in milliseconds.
    pub fn timing(&self) -> (i32, i32) {
        timing_ms(self.ticks, self.video.duration_ms(), self.looping)
    }
}
