//! The calls a game makes while its output device is still opening, kept in order and played on it
//! once it is open ([`SoundPlayer::wait_for`](super::SoundPlayer::wait_for)).

use std::sync::mpsc::{Receiver, TryRecvError};

use wolf_core::{AudioEngine, BgmTrack, SoundEffect, VideoAudio, VideoAudioState};

/// A call to the audio engine made while its device was still opening.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Deferred {
    Sound(SoundEffect),
    Bgm(BgmTrack),
    BgmLevel(f32),
    StopBgm,
    Bgs(i32, BgmTrack),
    BgsLevel(i32, f32),
    StopBgs(i32),
    StopSounds(Option<i32>),
    Video(VideoAudio),
    VideoState(String, VideoAudioState),
    VideoSeek(String, u32),
    StopVideo(String),
}

/// The most calls kept while the device opens. Opening takes a fraction of a second, a few
/// frames of calls; the bound only matters for a device that never answers, whose calls would
/// otherwise pile up for the whole run.
pub(super) const MAX_DEFERRED: usize = 1024;

/// The calls made while the device opens, in the order they were made.
#[derive(Debug, Default)]
pub(super) struct Journal {
    calls: Vec<Deferred>,
    /// Calls past [`MAX_DEFERRED`], not kept.
    dropped: usize,
}

impl Journal {
    /// Keeps `call`. A volume level right after a level of the same music replaces it, since
    /// only the last one is heard: a fade sets one every frame.
    pub(super) fn push(&mut self, call: Deferred) {
        match (self.calls.last_mut(), &call) {
            (Some(Deferred::BgmLevel(level)), Deferred::BgmLevel(next)) => {
                *level = *next;
                return;
            }
            (Some(Deferred::BgsLevel(channel, level)), Deferred::BgsLevel(next_channel, next))
                if channel == next_channel =>
            {
                *level = *next;
                return;
            }
            _ => {}
        }
        if self.calls.len() >= MAX_DEFERRED {
            self.dropped += 1;
            return;
        }
        self.calls.push(call);
    }

    /// The sound effects waiting to play.
    pub(super) fn sounds(&self) -> usize {
        self.calls
            .iter()
            .filter(|call| matches!(call, Deferred::Sound(_)))
            .count()
    }

    /// The calls kept, oldest first, and how many were not.
    pub(super) fn into_calls(self) -> (Vec<Deferred>, usize) {
        (self.calls, self.dropped)
    }
}

/// Makes `calls` on `engine`, in their order.
pub(super) fn replay(engine: &dyn AudioEngine, calls: Vec<Deferred>) {
    for call in calls {
        match call {
            Deferred::Sound(sound) => engine.play_sound(&sound),
            Deferred::Bgm(bgm) => engine.play_bgm(&bgm),
            Deferred::BgmLevel(level) => engine.set_bgm_level(level),
            Deferred::StopBgm => engine.stop_bgm(),
            Deferred::Bgs(channel, bgs) => engine.play_bgs(channel, &bgs),
            Deferred::BgsLevel(channel, level) => engine.set_bgs_level(channel, level),
            Deferred::StopBgs(channel) => engine.stop_bgs(channel),
            Deferred::StopSounds(channel) => engine.stop_sounds(channel),
            Deferred::Video(video) => engine.play_video_audio(&video),
            Deferred::VideoState(file, state) => engine.set_video_audio_state(&file, state),
            Deferred::VideoSeek(file, ms) => engine.seek_video_audio(&file, ms),
            Deferred::StopVideo(file) => engine.stop_video_audio(&file),
        }
    }
}

/// The device being opened, and the calls made meanwhile.
pub(super) struct Opening<O> {
    /// Where the opening thread sends the output, or why there is none.
    pub(super) ready: Receiver<Result<O, String>>,
    pub(super) journal: Journal,
}

impl<O> Opening<O> {
    /// The outcome of the opening when the thread has sent it; `None` while it is still at work.
    pub(super) fn poll(&self) -> Option<Result<O, String>> {
        match self.ready.try_recv() {
            Ok(opened) => Some(opened),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("the audio thread ended without an answer".to_owned()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn sound(file: &str) -> SoundEffect {
        SoundEffect::from_percents(file.to_owned(), 100, 100, 0.0)
    }

    fn track(file: &str) -> BgmTrack {
        BgmTrack::from_percents(file.to_owned(), 100, 100)
    }

    #[test]
    fn the_journal_keeps_calls_in_order_folds_fade_steps_and_is_bounded() {
        let mut journal = Journal::default();
        journal.push(Deferred::Bgm(track("BGM/a.ogg")));
        for level in [0.1, 0.2, 0.3] {
            journal.push(Deferred::BgmLevel(level));
        }
        journal.push(Deferred::BgsLevel(1, 0.5));
        journal.push(Deferred::BgsLevel(2, 0.5));
        journal.push(Deferred::BgsLevel(2, 0.7));
        journal.push(Deferred::Sound(sound("SE/a.ogg")));
        journal.push(Deferred::BgmLevel(0.4));
        assert_eq!(journal.sounds(), 1);
        let (calls, dropped) = journal.into_calls();
        assert_eq!(dropped, 0);
        assert_eq!(
            calls,
            [
                Deferred::Bgm(track("BGM/a.ogg")),
                Deferred::BgmLevel(0.3),
                Deferred::BgsLevel(1, 0.5),
                Deferred::BgsLevel(2, 0.7),
                Deferred::Sound(sound("SE/a.ogg")),
                Deferred::BgmLevel(0.4),
            ]
        );
        let mut journal = Journal::default();
        for _ in 0..MAX_DEFERRED + 3 {
            journal.push(Deferred::Sound(sound("SE/a.ogg")));
        }
        let (calls, dropped) = journal.into_calls();
        assert_eq!((calls.len(), dropped), (MAX_DEFERRED, 3));
    }
}
