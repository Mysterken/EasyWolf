// crates/wolf-host/src/video/player.rs
//! Playback of a video by the engine's frame clock.

use super::Video;

/// The engine's frames per second; a video advances by one of them per tick.
const TICKS_PER_SECOND: u128 = 60;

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
        let frames = self.video.frame_count();
        let elapsed = u128::from(self.ticks) * u128::from(info.fps_num)
            / (TICKS_PER_SECOND * u128::from(info.fps_den));
        let elapsed = usize::try_from(elapsed).unwrap_or(usize::MAX);
        if self.looping {
            elapsed % frames
        } else {
            elapsed.min(frames - 1)
        }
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
        let duration = self.video.duration_ms();
        let elapsed =
            u64::try_from(u128::from(self.ticks) * 1000 / TICKS_PER_SECOND).unwrap_or(u64::MAX);
        let position = if self.looping && duration > 0 {
            elapsed % duration
        } else {
            elapsed.min(duration)
        };
        (
            i32::try_from(position).unwrap_or(i32::MAX),
            i32::try_from(duration).unwrap_or(i32::MAX),
        )
    }
}
