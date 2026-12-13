//! The output device opened on a background thread, so that the window and its first frame do
//! not wait for the system's audio stack: the calls the game makes before the device is open are
//! kept, in order, and played on it once it opens ([`super::DesktopAudio::open_in_background`]).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};

use wolf_core::{AudioEngine, BgmTrack, SoundEffect, VideoAudio, VideoAudioState};
use wolf_host::native_audio::UiVoice;

use super::{AudioProbe, Backend};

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
pub(super) struct Opening {
    /// Where the opening thread sends the device, or why there is none.
    pub(super) ready: Receiver<Result<Backend, String>>,
    pub(super) journal: Journal,
}

impl Opening {
    /// The outcome of the opening when the thread has sent it; `None` while it is still at work.
    pub(super) fn poll(&self) -> Option<Result<Backend, String>> {
        match self.ready.try_recv() {
            Ok(opened) => Some(opened),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("the audio thread ended without an answer".to_owned()))
            }
        }
    }
}

/// The handles on the output the window needs beside the engine (which the host owns): the
/// stream's figures for the HUD and the voice of the settings modal's sounds. They exist once the
/// device is open; until then the window plays its cues nowhere.
#[derive(Clone, Default)]
pub struct OutputLinks(Rc<RefCell<Option<OutputHandles>>>);

/// The handles [`OutputLinks`] hands over once the device has opened (both `None` when it
/// could not).
pub struct OutputHandles {
    /// [`super::DesktopAudio::probe`].
    pub probe: Option<AudioProbe>,
    /// [`super::DesktopAudio::ui_voice`].
    pub ui_voice: Option<UiVoice>,
}

impl OutputLinks {
    /// Hands over the handles once, after the device has opened; `None` before and after.
    pub fn take(&self) -> Option<OutputHandles> {
        self.0.borrow_mut().take()
    }

    /// Publishes the handles of the device just opened.
    pub(super) fn fill(&self, handles: OutputHandles) {
        *self.0.borrow_mut() = Some(handles);
    }
}
