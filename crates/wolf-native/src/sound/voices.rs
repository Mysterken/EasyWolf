//! The sounds playing now on an output.

use std::cell::RefCell;
use std::collections::HashMap;

use rodio::source::ChannelVolume;
use rodio::{Player, Source};
use wolf_core::{BgmTrack, SoundEffect, VideoAudio, VideoAudioState};
use wolf_host::native_audio::{PcmSource, SoundFiles, SoundLibrary, VideoVoices, pan_gains};

use super::{Effect, SoundOutput};

/// A sound effect that may still be playing.
struct ActiveSound<E> {
    channel: i32,
    /// The file as asked for.
    file: String,
    handle: E,
}

/// The music, background sounds, sound effects and video tracks playing now, `E` being what plays
/// an effect on the front end's output.
pub struct Voices<E> {
    bgm: RefCell<Option<Player>>,
    /// One looping sink per BGS channel.
    bgs: RefCell<HashMap<i32, Player>>,
    /// Sound effects still playing, so a stop can reach them.
    sounds: RefCell<Vec<ActiveSound<E>>>,
    /// The sound of each video picture on screen.
    videos: VideoVoices,
}

impl<E> Default for Voices<E> {
    fn default() -> Self {
        Self {
            bgm: RefCell::new(None),
            bgs: RefCell::new(HashMap::new()),
            sounds: RefCell::new(Vec::new()),
            videos: VideoVoices::default(),
        }
    }
}

impl<E: Effect> Voices<E> {
    /// Whether music is playing or paused.
    pub fn has_bgm(&self) -> bool {
        self.bgm.borrow().is_some()
    }

    /// How many background sounds are playing or paused.
    pub fn bgs_count(&self) -> usize {
        self.bgs.borrow().len()
    }

    /// The sound effects not yet over.
    pub fn active_sounds(&self) -> usize {
        self.sounds
            .borrow()
            .iter()
            .filter(|sound| sound.handle.is_playing())
            .count()
    }

    /// Pauses every sound, or lets them go on from where they stopped.
    pub fn set_paused(&self, paused: bool) {
        let set = |sink: &Player| Effect::set_paused(sink, paused);
        self.bgm.borrow().iter().for_each(set);
        self.bgs.borrow().values().for_each(set);
        self.sounds
            .borrow()
            .iter()
            .for_each(|sound| sound.handle.set_paused(paused));
        // A video the game has paused stays paused when the app comes back.
        self.videos.set_suspended(paused);
    }

    /// Stops every sound on every channel and forgets them.
    pub fn stop_all(&self) {
        self.stop_bgm();
        for (_, sink) in self.bgs.borrow_mut().drain() {
            sink.stop();
        }
        for sound in self.sounds.borrow_mut().drain(..) {
            sound.handle.stop();
        }
        self.videos.stop_all();
    }

    pub(super) fn play_sound<F, O>(
        &self,
        library: &SoundLibrary<F>,
        output: &O,
        sound: &SoundEffect,
    ) where
        F: SoundFiles,
        O: SoundOutput<Effect = E>,
    {
        let Some(decoded) = library.decode(&sound.file, "SE") else {
            return;
        };
        let (left, right) = pan_gains(sound.pan);
        let source = PcmSource::new(&decoded)
            .amplify(sound.volume)
            .speed(sound.pitch);
        let panned = ChannelVolume::new(source, vec![left, right]);
        let mut sounds = self.sounds.borrow_mut();
        // Channel 0 has one handle per file, so a replay restarts it; other
        // channels play a copy each, which overlaps.
        sounds.retain(|active| {
            let restarted = sound.channel == 0
                && active.channel == 0
                && active.file.eq_ignore_ascii_case(&sound.file);
            if restarted {
                active.handle.stop();
            }
            !restarted && active.handle.is_playing()
        });
        sounds.push(ActiveSound {
            channel: sound.channel,
            file: sound.file.clone(),
            handle: output.effect(panned),
        });
    }

    pub(super) fn stop_sounds(&self, channel: Option<i32>) {
        self.sounds.borrow_mut().retain(|sound| {
            let stop = channel.is_none_or(|channel| channel == sound.channel);
            if stop {
                sound.handle.stop();
            }
            !stop && sound.handle.is_playing()
        });
    }

    /// Plays `bgm` looped, if it can be played (else reported by the library).
    pub(super) fn set_bgm(&self, sink: Option<Player>) {
        *self.bgm.borrow_mut() = sink;
    }

    pub(super) fn set_bgm_level(&self, level: f32) {
        if let Some(sink) = self.bgm.borrow().as_ref() {
            sink.set_volume(level);
        }
    }

    pub(super) fn stop_bgm(&self) {
        if let Some(sink) = self.bgm.borrow_mut().take() {
            sink.stop();
        }
    }

    pub(super) fn set_bgs(&self, channel: i32, sink: Player) {
        self.bgs.borrow_mut().insert(channel, sink);
    }

    pub(super) fn set_bgs_level(&self, channel: i32, level: f32) {
        if let Some(sink) = self.bgs.borrow().get(&channel) {
            sink.set_volume(level);
        }
    }

    pub(super) fn stop_bgs(&self, channel: i32) {
        if let Some(sink) = self.bgs.borrow_mut().remove(&channel) {
            sink.stop();
        }
    }

    pub(super) fn play_video<O: SoundOutput>(&self, output: &O, video: &VideoAudio) {
        self.videos.play(video, |source| output.player(source));
    }

    pub(super) fn set_video_state(&self, file: &str, state: VideoAudioState) {
        self.videos.set_state(file, state);
    }

    pub(super) fn seek_video<O: SoundOutput>(&self, output: &O, file: &str, ms: u32) {
        self.videos.seek(file, ms, |source| output.player(source));
    }

    pub(super) fn stop_video(&self, file: &str) {
        self.videos.stop(file);
    }

    /// A player on `output` looping `track`, or `None` (reported).
    pub(super) fn music_sink<F, O>(
        library: &SoundLibrary<F>,
        output: &O,
        track: &BgmTrack,
    ) -> Option<Player>
    where
        F: SoundFiles,
        O: SoundOutput,
    {
        let source = library.bgm_source(track)?;
        Some(output.player(source))
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn pausing_stops_every_sink_and_resuming_restarts_them() {
        let (sink, _queue) = Player::new();
        let (loop_sink, _loop_queue) = Player::new();
        let (sound_sink, _sound_queue) = Player::new();
        let playing = Voices::default();
        playing.set_bgm(Some(sink));
        playing.set_bgs(1, loop_sink);
        playing.sounds.borrow_mut().push(ActiveSound {
            channel: 0,
            file: "SE/blip.wav".to_owned(),
            handle: sound_sink,
        });
        let paused = |playing: &Voices<Player>| {
            (
                playing.bgm.borrow().as_ref().unwrap().is_paused(),
                playing.bgs.borrow()[&1].is_paused(),
                playing.sounds.borrow()[0].handle.is_paused(),
            )
        };
        assert_eq!(paused(&playing), (false, false, false));
        playing.set_paused(true);
        assert_eq!(paused(&playing), (true, true, true));
        playing.set_paused(false);
        assert_eq!(paused(&playing), (false, false, false));
    }

    #[test]
    fn stopping_everything_forgets_every_sound() {
        let (sink, _queue) = Player::new();
        let (loop_sink, _loop_queue) = Player::new();
        let playing: Voices<Player> = Voices::default();
        playing.set_bgm(Some(sink));
        playing.set_bgs(1, loop_sink);
        playing.stop_all();
        assert!(!playing.has_bgm());
        assert_eq!(playing.bgs_count(), 0);
        assert_eq!(playing.active_sounds(), 0);
    }
}
