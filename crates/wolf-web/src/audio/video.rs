//! The sound of video pictures on the page's `AudioContext`.
//!
//! A video's decoded track becomes one `AudioBuffer` played by an `AudioBufferSourceNode` through
//! a gain node of its own. A source node cannot be paused, re-timed or moved once it plays, so the
//! voice keeps a clock ([`VideoClock`]) of where in the track it is: a pause stops the node, and a
//! resume or a seek starts a new one at the clock's position. Speed and volume change on the live
//! node and gain.
//!
//! A context the browser still holds suspended is used as it is: a node started on it begins when
//! the context resumes, and the context's clock stands still until then, so the voice stays in step.

use std::collections::HashMap;

use wasm_bindgen::JsValue;
use web_sys::{AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, GainNode};
use wolf_core::{VideoAudio, VideoAudioClip, VideoAudioState};

use super::{Pcm, WebAudio, audio_buffer, stop};

/// The slowest rate a node is given: a video held at speed 0 is paused instead.
const MIN_SPEED: f32 = 0.01;

/// Where a video's track is, as time passes on the context's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
struct VideoClock {
    /// The track's length, in seconds.
    duration: f64,
    /// Whether the track wraps around at its end.
    looping: bool,
    /// The position, in seconds, at `anchor`.
    position: f64,
    /// The context time `position` was taken at.
    anchor: f64,
    /// Track seconds that pass per context second while running.
    speed: f64,
    /// Whether the track is moving (not paused).
    running: bool,
}

impl VideoClock {
    /// A held clock at `start` seconds, taken at context time `now`.
    fn new(duration: f64, looping: bool, start: f64, now: f64) -> Self {
        let mut clock = Self {
            duration,
            looping,
            position: 0.0,
            anchor: now,
            speed: 1.0,
            running: false,
        };
        clock.position = clock.fit(start);
        clock
    }

    /// `seconds` as a position in the track: wrapped for a looping one, held inside it otherwise.
    fn fit(&self, seconds: f64) -> f64 {
        if self.looping && self.duration > 0.0 {
            seconds.rem_euclid(self.duration)
        } else {
            seconds.clamp(0.0, self.duration.max(0.0))
        }
    }

    /// The position at context time `now`.
    fn at(&self, now: f64) -> f64 {
        if self.running {
            self.fit(self.position + (now - self.anchor).max(0.0) * self.speed)
        } else {
            self.position
        }
    }

    /// Changes the rate and whether the track moves, from `now` on, keeping the position.
    fn retarget(&mut self, now: f64, speed: f64, running: bool) {
        self.position = self.at(now);
        self.anchor = now;
        self.speed = speed;
        self.running = running;
    }

    /// Moves the track to `seconds`, as of `now`.
    fn seek(&mut self, now: f64, seconds: f64) {
        self.position = self.fit(seconds);
        self.anchor = now;
    }
}

/// `clip` as one sample vector per channel.
fn clip_pcm(clip: &VideoAudioClip) -> Pcm {
    let channels = usize::from(clip.channels.max(1));
    Pcm {
        sample_rate: clip.sample_rate.max(1),
        channels: (0..channels)
            .map(|channel| {
                clip.samples
                    .iter()
                    .skip(channel)
                    .step_by(channels)
                    .copied()
                    .collect()
            })
            .collect(),
    }
}

/// One video's sound.
pub(super) struct VideoVoice {
    buffer: AudioBuffer,
    gain: GainNode,
    looping: bool,
    /// The node playing the track; none while the video is paused.
    node: Option<AudioBufferSourceNode>,
    clock: VideoClock,
}

impl VideoVoice {
    /// A node playing the track from the clock's position at the clock's speed.
    fn spawn(&self, context: &AudioContext) -> Result<AudioBufferSourceNode, JsValue> {
        let node = context.create_buffer_source()?;
        node.set_buffer(Some(&self.buffer));
        node.set_loop(self.looping);
        // Rates stay within a few multiples of 1, exact in an f32.
        #[allow(clippy::cast_possible_truncation)]
        node.playback_rate().set_value(self.clock.speed as f32);
        node.connect_with_audio_node(&self.gain)?;
        node.start_with_when_and_grain_offset(0.0, self.clock.position)?;
        Ok(node)
    }

    /// Stops the node, if one plays.
    fn halt(&mut self) {
        if let Some(node) = self.node.take() {
            stop(&node);
        }
    }

    /// Plays the track as `state` says: the gain and rate follow at once, a pause stops the node,
    /// and a resume starts one where the clock stands.
    fn set_state(&mut self, context: &AudioContext, state: VideoAudioState) -> Result<(), JsValue> {
        let now = context.current_time();
        let speed = state.speed.max(MIN_SPEED);
        let running = !state.paused;
        self.clock.retarget(now, f64::from(speed), running);
        self.gain.gain().set_value(state.volume.max(0.0));
        match (running, &self.node) {
            (true, None) => self.node = Some(self.spawn(context)?),
            (true, Some(node)) => node.playback_rate().set_value(speed),
            (false, Some(_)) => self.halt(),
            (false, None) => {}
        }
        Ok(())
    }

    /// Moves the track to `ms`, playing on from there if it was playing.
    fn seek(&mut self, context: &AudioContext, ms: u32) -> Result<(), JsValue> {
        self.halt();
        self.clock
            .seek(context.current_time(), f64::from(ms) / 1000.0);
        if self.clock.running {
            self.node = Some(self.spawn(context)?);
        }
        Ok(())
    }

    /// Silences the voice for good.
    fn stop(mut self) {
        self.halt();
        let _ = self.gain.disconnect();
    }
}

/// How later calls name a video: files are matched without regard to case.
fn key(file: &str) -> String {
    file.to_ascii_lowercase()
}

/// The voices of the videos on screen, by file.
pub(super) type VideoVoices = std::cell::RefCell<HashMap<String, VideoVoice>>;

impl WebAudio {
    /// The context of a video's sound, unless there is none or it is closed.
    fn video_context(&self) -> Option<&AudioContext> {
        self.inner
            .context
            .as_ref()
            .filter(|context| context.state() != AudioContextState::Closed)
    }

    /// A voice for `video`, sounding as its state says.
    fn start_video(
        &self,
        context: &AudioContext,
        video: &VideoAudio,
    ) -> Result<VideoVoice, JsValue> {
        let buffer = audio_buffer(context, &clip_pcm(&video.clip))?;
        let gain = context.create_gain()?;
        self.connect_out(context, &gain, 0.0)?;
        let clock = VideoClock::new(
            buffer.duration(),
            video.looping,
            f64::from(video.start_ms) / 1000.0,
            context.current_time(),
        );
        let mut voice = VideoVoice {
            buffer,
            gain,
            looping: video.looping,
            node: None,
            clock,
        };
        voice.set_state(context, video.state)?;
        Ok(voice)
    }

    pub(super) fn play_video(&self, video: &VideoAudio) {
        self.stop_video(&video.file);
        let Some(context) = self.video_context() else {
            return;
        };
        match self.start_video(context, video) {
            Ok(voice) => {
                self.inner
                    .videos
                    .borrow_mut()
                    .insert(key(&video.file), voice);
            }
            Err(error) => self.report(&video.file, &format!("{error:?}")),
        }
    }

    pub(super) fn set_video_state(&self, file: &str, state: VideoAudioState) {
        let Some(context) = self.video_context() else {
            return;
        };
        let result = self
            .inner
            .videos
            .borrow_mut()
            .get_mut(&key(file))
            .map(|voice| voice.set_state(context, state));
        if let Some(Err(error)) = result {
            self.report(file, &format!("{error:?}"));
        }
    }

    pub(super) fn seek_video(&self, file: &str, ms: u32) {
        let Some(context) = self.video_context() else {
            return;
        };
        let result = self
            .inner
            .videos
            .borrow_mut()
            .get_mut(&key(file))
            .map(|voice| voice.seek(context, ms));
        if let Some(Err(error)) = result {
            self.report(file, &format!("{error:?}"));
        }
    }

    pub(super) fn stop_video(&self, file: &str) {
        let voice = self.inner.videos.borrow_mut().remove(&key(file));
        if let Some(voice) = voice {
            voice.stop();
        }
    }

    /// Stops every video's sound.
    pub(super) fn stop_all_videos(&self) {
        let voices: Vec<VideoVoice> = self
            .inner
            .videos
            .borrow_mut()
            .drain()
            .map(|(_, voice)| voice)
            .collect();
        for voice in voices {
            voice.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn running(clock: &mut VideoClock, now: f64, speed: f64) {
        clock.retarget(now, speed, true);
    }

    #[test]
    fn a_held_clock_stays_where_it_is() {
        let clock = VideoClock::new(10.0, false, 2.5, 100.0);
        assert_eq!(clock.at(100.0), 2.5);
        assert_eq!(clock.at(400.0), 2.5);
    }

    #[test]
    fn a_running_clock_advances_at_its_speed_and_a_retarget_keeps_the_position() {
        let mut clock = VideoClock::new(100.0, false, 1.0, 0.0);
        running(&mut clock, 10.0, 2.0);
        assert_eq!(clock.at(10.0), 1.0);
        assert_eq!(clock.at(13.0), 7.0);
        // Paused at 13: the position is where it was reached.
        clock.retarget(13.0, 2.0, false);
        assert_eq!(clock.at(50.0), 7.0);
        // Resumed at half speed.
        clock.retarget(50.0, 0.5, true);
        assert_eq!(clock.at(54.0), 9.0);
    }

    #[test]
    fn a_one_shot_clock_stops_at_the_end_and_a_looping_one_wraps() {
        let mut once = VideoClock::new(4.0, false, 0.0, 0.0);
        running(&mut once, 0.0, 1.0);
        assert_eq!(once.at(9.0), 4.0);

        let mut looped = VideoClock::new(4.0, true, 0.0, 0.0);
        running(&mut looped, 0.0, 1.0);
        assert_eq!(looped.at(9.0), 1.0);
        // A start past the end wraps; a negative one wraps from the end.
        assert_eq!(VideoClock::new(4.0, true, 9.0, 0.0).position, 1.0);
        assert_eq!(VideoClock::new(4.0, false, 9.0, 0.0).position, 4.0);
        assert_eq!(VideoClock::new(4.0, false, -1.0, 0.0).position, 0.0);
    }

    #[test]
    fn a_seek_moves_the_position_and_keeps_the_motion() {
        let mut clock = VideoClock::new(10.0, false, 0.0, 0.0);
        running(&mut clock, 0.0, 1.0);
        clock.seek(5.0, 8.0);
        assert_eq!(clock.at(6.0), 9.0);
        assert!(clock.running);
        clock.seek(6.0, 99.0);
        assert_eq!(clock.at(6.0), 10.0, "a seek past the end stops at the end");
    }

    #[test]
    fn an_empty_track_has_no_length_to_wrap_by() {
        let mut clock = VideoClock::new(0.0, true, 3.0, 0.0);
        running(&mut clock, 0.0, 1.0);
        assert_eq!(clock.at(5.0), 0.0);
    }

    #[test]
    fn the_samples_are_split_into_one_vector_per_channel() {
        let clip = VideoAudioClip {
            sample_rate: 22_050,
            channels: 2,
            samples: vec![0.1, -0.1, 0.2, -0.2, 0.3, -0.3].into(),
        };
        let pcm = clip_pcm(&clip);
        assert_eq!(pcm.sample_rate, 22_050);
        assert_eq!(
            pcm.channels,
            vec![vec![0.1, 0.2, 0.3], vec![-0.1, -0.2, -0.3]]
        );
        assert_eq!(pcm.frames(), 3);
    }

    #[test]
    fn a_clip_of_no_channels_is_read_as_mono() {
        let clip = VideoAudioClip {
            sample_rate: 0,
            channels: 0,
            samples: vec![0.5, 0.25].into(),
        };
        let pcm = clip_pcm(&clip);
        assert_eq!((pcm.sample_rate, pcm.channels), (1, vec![vec![0.5, 0.25]]));
    }

    #[test]
    fn files_are_matched_without_regard_to_case() {
        assert_eq!(key("Movie/A.ogv"), key("movie/a.OGV"));
    }
}
