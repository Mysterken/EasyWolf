//! The sound of video pictures on a native front end's `rodio` output.
//!
//! A video's decoded track ([`VideoAudioClip`]) plays through one [`Player`] per video file. The
//! front end only says how a player is started (on its own mixer, with its own latency tricks);
//! the bookkeeping of which videos are sounding, and what pausing, speeding up, re-volume-ing,
//! seeking and stopping them means, is the same everywhere and lives here.
//!
//! Seeking starts the track again from the new position on a fresh player rather than asking the
//! player to seek: a looping or shared-sample source cannot be asked, and a restart costs one
//! cheap source (the samples are shared, never copied).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use rodio::{ChannelCount, Player, SampleRate, Source};
use wolf_core::{VideoAudio, VideoAudioClip, VideoAudioState};

use super::sources::{channel_count, sample_rate};

/// The slowest rate a player is given: a video held at speed 0 is paused instead.
const MIN_SPEED: f32 = 0.01;

/// A video track streamed from a chosen position, once or forever.
pub struct ClipSource {
    samples: Arc<[f32]>,
    pos: usize,
    channels: u16,
    rate: u32,
    looping: bool,
}

impl ClipSource {
    /// The track of `clip` from `from_ms` milliseconds on. A position past the end of a one-shot
    /// track starts it finished; for a looping one it wraps around.
    pub fn new(clip: &VideoAudioClip, looping: bool, from_ms: u32) -> Self {
        let channels = clip.channels.max(1);
        let rate = clip.sample_rate.max(1);
        let frames = clip.samples.len() / usize::from(channels);
        let wanted = u64::from(from_ms) * u64::from(rate) / 1000;
        let mut frame = usize::try_from(wanted).unwrap_or(usize::MAX);
        if looping && frames > 0 {
            frame %= frames;
        } else {
            frame = frame.min(frames);
        }
        Self {
            samples: Arc::clone(&clip.samples),
            pos: frame * usize::from(channels),
            channels,
            rate,
            looping,
        }
    }
}

impl Iterator for ClipSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.pos >= self.samples.len() {
            if !self.looping {
                return None;
            }
            self.pos = 0;
        }
        // An empty track has nothing at 0 either, and ends here.
        let sample = self.samples.get(self.pos).copied()?;
        self.pos += 1;
        Some(sample)
    }
}

impl Source for ClipSource {
    /// The format never changes, so the span lasts as long as the track.
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        channel_count(self.channels)
    }

    fn sample_rate(&self) -> SampleRate {
        sample_rate(self.rate)
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

/// A video whose sound is playing (or held).
struct Voice {
    player: Player,
    clip: VideoAudioClip,
    looping: bool,
    state: VideoAudioState,
}

/// The sounds of the videos on screen, one per video file.
#[derive(Default)]
pub struct VideoVoices {
    voices: RefCell<HashMap<String, Voice>>,
    /// Whether the whole output is held (the app is in the background): every voice stays silent
    /// until it ends, whatever its own state says.
    suspended: Cell<bool>,
}

/// How later calls name a video: files are matched without regard to case, as the game's own
/// files are.
fn key(file: &str) -> String {
    file.to_ascii_lowercase()
}

impl VideoVoices {
    /// Gives `player` the volume, speed and pause of `state`.
    fn apply(&self, player: &Player, state: VideoAudioState) {
        player.set_volume(state.volume.max(0.0));
        player.set_speed(state.speed.max(MIN_SPEED));
        if state.paused || self.suspended.get() {
            player.pause();
        } else {
            player.play();
        }
    }

    /// Starts `video`'s sound, replacing the one of the same file. `start` plays the source it is
    /// given and returns the player.
    pub fn play(&self, video: &VideoAudio, start: impl FnOnce(ClipSource) -> Player) {
        self.stop(&video.file);
        let player = start(ClipSource::new(&video.clip, video.looping, video.start_ms));
        self.apply(&player, video.state);
        self.voices.borrow_mut().insert(
            key(&video.file),
            Voice {
                player,
                clip: video.clip.clone(),
                looping: video.looping,
                state: video.state,
            },
        );
    }

    /// Sets how the sound of `file` plays now; a video that is not sounding is left alone.
    pub fn set_state(&self, file: &str, state: VideoAudioState) {
        if let Some(voice) = self.voices.borrow_mut().get_mut(&key(file)) {
            voice.state = state;
            self.apply(&voice.player, state);
        }
    }

    /// Moves the sound of `file` to `ms` milliseconds by starting it again from there, in the
    /// state it has. `start` is as in [`Self::play`]. A track that had ended plays again.
    pub fn seek(&self, file: &str, ms: u32, start: impl FnOnce(ClipSource) -> Player) {
        let Some(voice) = self.voices.borrow_mut().remove(&key(file)) else {
            return;
        };
        voice.player.stop();
        let player = start(ClipSource::new(&voice.clip, voice.looping, ms));
        self.apply(&player, voice.state);
        self.voices
            .borrow_mut()
            .insert(key(file), Voice { player, ..voice });
    }

    /// Stops the sound of `file` at once.
    pub fn stop(&self, file: &str) {
        if let Some(voice) = self.voices.borrow_mut().remove(&key(file)) {
            voice.player.stop();
        }
    }

    /// Stops every video's sound.
    pub fn stop_all(&self) {
        for (_, voice) in self.voices.borrow_mut().drain() {
            voice.player.stop();
        }
    }

    /// Holds every voice (the app went to the background), or lets those the game has not paused
    /// go on.
    pub fn set_suspended(&self, suspended: bool) {
        self.suspended.set(suspended);
        for voice in self.voices.borrow().values() {
            self.apply(&voice.player, voice.state);
        }
    }

    /// The number of videos that have a voice, sounding or held.
    pub fn len(&self) -> usize {
        self.voices.borrow().len()
    }

    /// Whether no video has a voice.
    pub fn is_empty(&self) -> bool {
        self.voices.borrow().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_audio::output::Mixing;
    use pretty_assertions::assert_eq;
    use rodio::mixer::{MixerSource, mixer};

    /// A stereo clip at the mixer's rate whose left and right samples of frame `n` are `n / 1000`
    /// and `-n / 1000`; 48 frames last 1 ms.
    fn clip(frames: u16) -> VideoAudioClip {
        let samples: Vec<f32> = (0..frames)
            .flat_map(|n| {
                let value = f32::from(n) / 1000.0;
                [value, -value]
            })
            .collect();
        VideoAudioClip {
            sample_rate: 48_000,
            channels: 2,
            samples: samples.into(),
        }
    }

    fn video(clip: VideoAudioClip, looping: bool, start_ms: u32) -> VideoAudio {
        VideoAudio {
            file: "Movie/a.ogv".to_owned(),
            clip,
            looping,
            start_ms,
            state: VideoAudioState::default(),
        }
    }

    fn rig() -> (Mixing, MixerSource) {
        let (handle, source) = mixer(
            ChannelCount::new(2).unwrap(),
            SampleRate::new(48_000).unwrap(),
        );
        (Mixing::Direct(handle), source)
    }

    fn pull(source: MixerSource, samples: usize) -> Vec<f32> {
        source.take(samples).collect()
    }

    #[test]
    fn a_track_starts_at_the_position_it_is_given() {
        let (mixing, source) = rig();
        let voices = VideoVoices::default();
        // 5 ms is frame 240.
        voices.play(&video(clip(480), false, 5), |s| mixing.sink_with(s));
        let out = pull(source, 4);
        assert_eq!(out, vec![0.240, -0.240, 0.241, -0.241]);
        assert_eq!(voices.len(), 1);
    }

    #[test]
    fn a_one_shot_track_ends_and_a_looping_one_wraps() {
        let (mixing, source) = rig();
        let voices = VideoVoices::default();
        voices.play(&video(clip(3), false, 0), |s| mixing.sink_with(s));
        // The player's queue goes on in silence after the track.
        assert_eq!(
            pull(source, 10),
            vec![0.0, 0.0, 0.001, -0.001, 0.002, -0.002, 0.0, 0.0, 0.0, 0.0]
        );

        let (mixing, source) = rig();
        voices.play(&video(clip(3), true, 0), |s| mixing.sink_with(s));
        let left: Vec<f32> = pull(source, 16).into_iter().step_by(2).collect();
        assert_eq!(left, vec![0.0, 0.001, 0.002, 0.0, 0.001, 0.002, 0.0, 0.001]);
    }

    #[test]
    fn a_start_past_the_end_of_a_one_shot_track_is_silent_and_a_loop_wraps_it() {
        let one_shot = ClipSource::new(&clip(48), false, 100);
        assert_eq!(one_shot.count(), 0);
        // 1 ms is the whole 48-frame track, so a loop is back at its start; 3 ms is frame 144 of
        // a 96-frame track, half a lap in.
        let mut looped = ClipSource::new(&clip(48), true, 1);
        assert_eq!(looped.next(), Some(0.0));
        let halfway = ClipSource::new(&clip(96), true, 3);
        assert_eq!(halfway.take(1).collect::<Vec<_>>(), vec![0.048]);
    }

    #[test]
    fn the_state_reaches_the_player_and_a_pause_holds_it() {
        let (mixing, _source) = rig();
        let voices = VideoVoices::default();
        voices.play(&video(clip(480), false, 0), |s| mixing.sink_with(s));
        let paused = VideoAudioState {
            paused: true,
            speed: 2.0,
            volume: 0.5,
        };
        voices.set_state("movie/A.OGV", paused);
        {
            let all = voices.voices.borrow();
            let player = &all.get("movie/a.ogv").unwrap().player;
            assert!(player.is_paused());
            assert_eq!(player.speed(), 2.0);
            assert_eq!(player.volume(), 0.5);
        }
        voices.set_state(
            "Movie/a.ogv",
            VideoAudioState {
                paused: false,
                speed: 0.0,
                volume: -1.0,
            },
        );
        let all = voices.voices.borrow();
        let player = &all.get("movie/a.ogv").unwrap().player;
        assert!(!player.is_paused());
        assert_eq!(
            player.speed(),
            MIN_SPEED,
            "a rate of 0 never reaches the player"
        );
        assert_eq!(player.volume(), 0.0, "a negative gain is silence");
    }

    #[test]
    fn a_seek_restarts_the_track_from_there_in_the_state_it_had() {
        let (mixing, source) = rig();
        let voices = VideoVoices::default();
        let held = VideoAudioState {
            paused: true,
            ..VideoAudioState::default()
        };
        let mut start = video(clip(480), false, 0);
        start.state = held;
        voices.play(&start, |s| mixing.sink_with(s));
        voices.seek("Movie/a.ogv", 5, |s| mixing.sink_with(s));
        assert_eq!(voices.len(), 1);
        {
            let all = voices.voices.borrow();
            assert!(all.get("movie/a.ogv").unwrap().player.is_paused());
        }
        voices.set_state("Movie/a.ogv", VideoAudioState::default());
        assert_eq!(pull(source, 2), vec![0.240, -0.240]);
    }

    #[test]
    fn a_seek_or_state_for_a_video_that_is_not_sounding_does_nothing() {
        let (mixing, _source) = rig();
        let voices = VideoVoices::default();
        voices.seek("none.ogv", 10, |s| mixing.sink_with(s));
        voices.set_state("none.ogv", VideoAudioState::default());
        assert!(voices.is_empty());
    }

    #[test]
    fn stopping_silences_one_video_or_all_and_a_replay_replaces_the_voice() {
        let (mixing, source) = rig();
        let voices = VideoVoices::default();
        voices.play(&video(clip(480), true, 0), |s| mixing.sink_with(s));
        voices.play(&video(clip(480), true, 0), |s| mixing.sink_with(s));
        assert_eq!(voices.len(), 1, "the same file keeps one voice");
        voices.stop("MOVIE/A.OGV");
        assert!(voices.is_empty());
        assert!(
            pull(source, 64).iter().all(|sample| *sample == 0.0),
            "nothing sounds any more"
        );

        let mut other = video(clip(480), true, 0);
        other.file = "Movie/b.ogv".to_owned();
        voices.play(&video(clip(480), true, 0), |s| mixing.sink_with(s));
        voices.play(&other, |s| mixing.sink_with(s));
        assert_eq!(voices.len(), 2);
        voices.stop_all();
        assert!(voices.is_empty());
    }

    #[test]
    fn a_suspended_output_holds_every_voice_but_the_ones_the_game_paused() {
        let (mixing, _source) = rig();
        let voices = VideoVoices::default();
        voices.play(&video(clip(480), true, 0), |s| mixing.sink_with(s));
        let mut held = video(clip(480), true, 0);
        held.file = "Movie/b.ogv".to_owned();
        held.state.paused = true;
        voices.play(&held, |s| mixing.sink_with(s));
        let paused = |file: &str| voices.voices.borrow().get(file).unwrap().player.is_paused();

        voices.set_suspended(true);
        assert!(paused("movie/a.ogv") && paused("movie/b.ogv"));
        voices.set_suspended(false);
        assert!(!paused("movie/a.ogv"), "it plays on");
        assert!(paused("movie/b.ogv"), "the game's own pause stays");
    }
}
