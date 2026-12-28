//! Playback of a video by the engine's frame clock.

use super::{DecodedVideoAudio, Video};
use wolf_render::YuvFrame;

/// Units of the player's virtual clock in a millisecond: one engine frame at normal speed is
/// 1000 / 60 ms, so at `speed_pct` percent it is exactly `1000 * speed_pct` units and the clock
/// never rounds.
const UNITS_PER_MS: u128 = 6000;

/// The stream frame the sequence number `seq` shows in a video of `frames`
/// frames: it wraps when `looping` and otherwise holds the last frame.
pub fn seq_to_frame(seq: u64, frames: usize, looping: bool) -> usize {
    let seq = usize::try_from(seq).unwrap_or(usize::MAX);
    if looping {
        seq % frames
    } else {
        seq.min(frames - 1)
    }
}

/// The virtual clock a video plays by: each engine frame adds `1000 / 60` ms scaled by the
/// playback speed while the video plays; a pause stops it and a seek sets it. It keeps no
/// duration, so it can run before the video has been opened; the owner bounds the value it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackClock {
    /// Video time played, in 1/6000 ms.
    elapsed: u128,
    playing: bool,
    /// Playback speed in percent of normal.
    speed_pct: u32,
}

impl Default for PlaybackClock {
    fn default() -> Self {
        Self {
            elapsed: 0,
            playing: true,
            speed_pct: 100,
        }
    }
}

impl PlaybackClock {
    /// Plays (`true`) or pauses (`false`) the clock, keeping its speed.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    /// Sets the speed in percent of normal: `0` or less pauses, anything above plays at that
    /// rate (`200` is twice as fast).
    pub fn set_speed_pct(&mut self, speed_pct: i32) {
        match u32::try_from(speed_pct) {
            Ok(speed) if speed > 0 => {
                self.speed_pct = speed;
                self.playing = true;
            }
            _ => self.playing = false,
        }
    }

    /// Moves the clock to `ms` milliseconds (below zero is the start).
    pub fn seek_ms(&mut self, ms: i32) {
        self.elapsed = u128::try_from(ms).unwrap_or(0) * UNITS_PER_MS;
    }

    /// Adds one engine frame at the playback speed; whether the clock moved.
    pub fn tick(&mut self) -> bool {
        if !self.playing {
            return false;
        }
        self.elapsed = self
            .elapsed
            .saturating_add(1000 * u128::from(self.speed_pct));
        true
    }

    /// Whether the clock runs.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The playback speed as a factor: `1.0` is normal.
    pub fn speed(&self) -> f32 {
        // Percentages stay far below 2^24, so the cast is exact.
        #[allow(
            clippy::as_conversions,
            reason = "a speed percentage is exact in an f32"
        )]
        let factor = self.speed_pct as f32 / 100.0;
        factor
    }

    /// The clock in 1/6000 ms.
    pub fn units(&self) -> u128 {
        self.elapsed
    }

    /// Sets the clock in 1/6000 ms.
    pub fn set_units(&mut self, units: u128) {
        self.elapsed = units;
    }

    /// The presentation sequence number the clock stands at in a video of `fps_num / fps_den`
    /// frames per second; it counts up without bound, also across the loops of a repeating one.
    pub fn seq(&self, fps_num: u32, fps_den: u32) -> u64 {
        let seq =
            self.elapsed * u128::from(fps_num) / (UNITS_PER_MS * 1000 * u128::from(fps_den.max(1)));
        u64::try_from(seq).unwrap_or(u64::MAX)
    }

    /// The playback position in milliseconds of a video of `duration_ms`: it wraps when
    /// `looping` and otherwise holds at the end.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn position_ms(&self, duration_ms: u64, looping: bool) -> i32 {
        let ms = u64::try_from(self.elapsed / UNITS_PER_MS).unwrap_or(u64::MAX);
        let position = if looping && duration_ms > 0 {
            ms % duration_ms
        } else {
            ms.min(duration_ms)
        };
        i32::try_from(position).unwrap_or(i32::MAX)
    }
}

/// A video playing from its first frame, one engine frame per [`Self::advance`] at normal speed.
///
/// The clock is virtual: each tick adds `1000 / 60` ms scaled by the playback speed while the
/// video plays, a pause stops it and a seek sets it.
pub struct VideoPlayer {
    video: Video,
    looping: bool,
    clock: PlaybackClock,
    /// The video frame the decoder shows.
    shown: usize,
}

impl VideoPlayer {
    /// Starts `video` at its first frame at normal speed; it repeats when `looping`, and
    /// otherwise holds its last frame.
    pub fn new(mut video: Video, looping: bool) -> Self {
        video.seek(0);
        Self {
            video,
            looping,
            clock: PlaybackClock::default(),
            shown: 0,
        }
    }

    /// Width and height of the picture, in pixels.
    pub fn size(&self) -> (u32, u32) {
        let info = self.video.info();
        (info.width, info.height)
    }

    /// The length of the video in clock units.
    fn duration_units(&self) -> u128 {
        u128::from(self.video.duration_ms()) * UNITS_PER_MS
    }

    /// Wraps the clock into the video when it loops and stops it at the end otherwise.
    fn bound_clock(&mut self) {
        let duration = self.duration_units();
        let elapsed = self.clock.units();
        self.clock.set_units(if duration == 0 {
            0
        } else if self.looping {
            elapsed % duration
        } else {
            elapsed.min(duration)
        });
    }

    /// The video frame the clock stands at.
    fn target_frame(&self) -> usize {
        let info = self.video.info();
        let seq = self.clock.seq(info.fps_num, info.fps_den);
        seq_to_frame(seq, self.video.frame_count(), self.looping)
    }

    /// Brings the decoder to the clock's frame; whether the picture changed.
    fn show_target(&mut self) -> bool {
        let target = self.target_frame();
        if target == self.shown {
            return false;
        }
        self.video.seek(target);
        self.shown = target;
        true
    }

    /// Plays (`true`) or pauses (`false`) the video, keeping its speed.
    pub fn set_playing(&mut self, playing: bool) {
        self.clock.set_playing(playing);
    }

    /// Sets the playback speed in percent of normal: `0` or less pauses the video, anything
    /// above plays it at that rate (`200` is twice as fast).
    pub fn set_speed_pct(&mut self, speed_pct: i32) {
        self.clock.set_speed_pct(speed_pct);
    }

    /// Moves the playback position to `ms` milliseconds (below zero is the start); a looping
    /// video wraps a position past its end and any other holds at the end. The picture changes
    /// at once, whether the video plays or is paused; whether the picture changed.
    pub fn seek_ms(&mut self, ms: i32) -> bool {
        self.clock.seek_ms(ms);
        self.bound_clock();
        self.show_target()
    }

    /// Moves the clock on by one engine frame at the playback speed; whether the picture
    /// changed. A paused video does not move.
    pub fn advance(&mut self) -> bool {
        if !self.clock.tick() {
            return false;
        }
        self.bound_clock();
        self.show_target()
    }

    /// The picture now shown, top-down RGBA bytes; `None` while no frame of
    /// the video could be decoded.
    pub fn rgba(&mut self) -> Option<&[u8]> {
        self.video.rgba()
    }

    /// The picture now shown as planar 4:2:0, held in `buffer` ([`Video::planar`]).
    ///
    /// # Errors
    ///
    /// Gives `buffer` back when the video has no such picture.
    pub fn planar(&mut self, buffer: Vec<u8>) -> Result<YuvFrame, Vec<u8>> {
        self.video.planar(buffer)
    }

    /// Whether every pixel of [`Self::rgba`] is fully opaque ([`Video::is_opaque`]).
    pub fn is_opaque(&self) -> bool {
        self.video.is_opaque()
    }

    /// Whether the clock runs (a pause or a speed of 0 or less stops it).
    pub fn is_playing(&self) -> bool {
        self.clock.is_playing()
    }

    /// The playback speed as a factor of normal.
    pub fn speed(&self) -> f32 {
        self.clock.speed()
    }

    /// The decoded audio track of the video, when it has one.
    pub fn audio_pcm(&self) -> Option<&DecodedVideoAudio> {
        self.video.audio_pcm()
    }

    /// The playback position exactly, in 1/6000 ms ([`PlaybackClock::units`]).
    #[must_use]
    pub fn clock_units(&self) -> u128 {
        self.clock.units()
    }

    /// Puts the playback position back where [`Self::clock_units`] read it; whether the
    /// picture changed.
    pub fn set_clock_units(&mut self, units: u128) -> bool {
        self.clock.set_units(units);
        self.bound_clock();
        self.show_target()
    }

    /// The playback position and the length of the video, in milliseconds.
    pub fn timing(&self) -> (i32, i32) {
        let position = i32::try_from(self.clock.units() / UNITS_PER_MS).unwrap_or(i32::MAX);
        let duration = i32::try_from(self.video.duration_ms()).unwrap_or(i32::MAX);
        (position, duration)
    }
}
