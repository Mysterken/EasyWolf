//! The player: a game's sound library and the output it plays on.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use wolf_core::{AudioEngine, BgmTrack, SoundEffect, VideoAudio, VideoAudioState};
use wolf_host::native_audio::{SoundFiles, SoundLibrary};

use super::journal::{Deferred, Journal, Opening, replay};
use super::{SoundOutput, Voices};

/// A game's files as the player reads them.
pub trait GameSounds: SoundFiles {
    /// The files found unplayable since the last call, for the host to report.
    fn take_errors(&self) -> Vec<String> {
        Vec::new()
    }
}

/// An open output and what plays on it. The output is dropped first, so its stream stops before
/// the players go.
struct Open<O: SoundOutput> {
    output: O,
    voices: Rc<Voices<O::Effect>>,
}

/// Told the output once it is open, or why there is none.
type OnOpen<O> = Box<dyn Fn(Result<&O, &str>)>;

/// Plays a game's sound on an output, or nothing when there is none (headless machines, a device
/// still opening): every call is then a no-op, or kept until the device opens.
pub struct SoundPlayer<F, O: SoundOutput> {
    library: SoundLibrary<F>,
    /// The open output; empty while it is still opening, and for good without one.
    open: OnceCell<Open<O>>,
    /// The device opening on another thread and the calls made meanwhile.
    opening: RefCell<Option<Opening<O>>>,
    on_open: Option<OnOpen<O>>,
}

impl<F: GameSounds, O: SoundOutput> SoundPlayer<F, O> {
    /// A player of the sounds of `files` with no output yet.
    pub fn new(files: F) -> Self {
        Self {
            library: SoundLibrary::new(files),
            open: OnceCell::new(),
            opening: RefCell::new(None),
            on_open: None,
        }
    }

    /// The game's sounds.
    pub fn library(&self) -> &SoundLibrary<F> {
        &self.library
    }

    /// The game's sounds, to set where they and the SoundFont come from.
    pub fn library_mut(&mut self) -> &mut SoundLibrary<F> {
        &mut self.library
    }

    /// The open output; `None` while it is opening or without one.
    pub fn output(&self) -> Option<&O> {
        self.open.get().map(|open| &open.output)
    }

    /// What plays on the output, to be paused and stopped from outside once the player is with the
    /// host; `None` without an output.
    pub fn voices(&self) -> Option<&Rc<Voices<O::Effect>>> {
        self.open.get().map(|open| &open.voices)
    }

    /// Calls `hook` when a device opened later has answered ([`Self::wait_for`], [`Self::install`]).
    pub fn on_open(&mut self, hook: impl Fn(Result<&O, &str>) + 'static) {
        self.on_open = Some(Box::new(hook));
    }

    /// Keeps the calls made from now on until `ready` sends the device.
    pub fn wait_for(&self, ready: Receiver<Result<O, String>>) {
        *self.opening.borrow_mut() = Some(Opening {
            ready,
            journal: Journal::default(),
        });
    }

    /// Whether the device is still opening.
    pub fn is_opening(&self) -> bool {
        self.attach_if_ready();
        self.opening.borrow().is_some()
    }

    /// Plays on the device `opened`, or stays silent without one.
    pub fn install(&self, opened: Result<O, String>) {
        let output = match opened {
            Ok(output) => output,
            Err(error) => {
                if let Some(hook) = &self.on_open {
                    hook(Err(&error));
                }
                return;
            }
        };
        // MIDI is synthesized at the device's rate, so the mixer does not resample it.
        if let Some(rate) = output.midi_rate() {
            self.library.set_midi_rate(rate);
        }
        let open = self.open.get_or_init(|| Open {
            output,
            voices: Rc::default(),
        });
        if let Some(hook) = &self.on_open {
            hook(Ok(&open.output));
        }
    }

    /// Takes the device when the opening thread has sent it, then makes on it the calls kept
    /// meanwhile; does nothing while it is still opening, or once it has opened.
    fn attach_if_ready(&self) {
        let (opened, journal) = {
            let mut slot = self.opening.borrow_mut();
            let Some(opened) = slot.as_ref().and_then(Opening::poll) else {
                return;
            };
            let Some(opening) = slot.take() else {
                return;
            };
            (opened, opening.journal)
        };
        self.install(opened);
        let (calls, dropped) = journal.into_calls();
        if dropped > 0 {
            log::warn!("{dropped} audio calls made while the device opened were not kept");
        }
        replay(self, calls);
    }

    /// Keeps the call `call` makes while the device is still opening; whether it was kept (the
    /// caller then does nothing more).
    fn defer(&self, call: impl FnOnce() -> Deferred) -> bool {
        self.attach_if_ready();
        let mut slot = self.opening.borrow_mut();
        match slot.as_mut() {
            Some(opening) => {
                opening.journal.push(call());
                true
            }
            None => false,
        }
    }

    fn open(&self) -> Option<&Open<O>> {
        self.open.get()
    }
}

impl<F: GameSounds, O: SoundOutput> AudioEngine for SoundPlayer<F, O> {
    fn take_errors(&self) -> Vec<String> {
        // Called on every tick: where a device still opening is picked up.
        self.attach_if_ready();
        self.library.files.take_errors()
    }

    fn active_sounds(&self) -> usize {
        self.attach_if_ready();
        if let Some(opening) = self.opening.borrow().as_ref() {
            return opening.journal.sounds();
        }
        self.open().map_or(0, |open| open.voices.active_sounds())
    }

    fn play_sound(&self, sound: &SoundEffect) {
        if self.defer(|| Deferred::Sound(sound.clone())) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.play_sound(&self.library, &open.output, sound);
        }
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        if self.defer(|| Deferred::Bgm(bgm.clone())) {
            return;
        }
        let Some(open) = self.open() else {
            return;
        };
        self.stop_bgm();
        open.voices.set_bgm(Voices::<O::Effect>::music_sink(
            &self.library,
            &open.output,
            bgm,
        ));
    }

    fn set_bgm_level(&self, level: f32) {
        if self.defer(|| Deferred::BgmLevel(level)) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.set_bgm_level(level);
        }
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        if self.defer(|| Deferred::Bgs(channel, bgs.clone())) {
            return;
        }
        let Some(open) = self.open() else {
            return;
        };
        self.stop_bgs(channel);
        if let Some(sink) = Voices::<O::Effect>::music_sink(&self.library, &open.output, bgs) {
            open.voices.set_bgs(channel, sink);
        }
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        if self.defer(|| Deferred::BgsLevel(channel, level)) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.set_bgs_level(channel, level);
        }
    }

    fn stop_bgs(&self, channel: i32) {
        if self.defer(|| Deferred::StopBgs(channel)) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.stop_bgs(channel);
        }
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        if self.defer(|| Deferred::StopSounds(channel)) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.stop_sounds(channel);
        }
    }

    fn stop_bgm(&self) {
        if self.defer(|| Deferred::StopBgm) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.stop_bgm();
        }
    }

    fn play_video_audio(&self, video: &VideoAudio) {
        if self.defer(|| Deferred::Video(video.clone())) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.play_video(&open.output, video);
        }
    }

    fn set_video_audio_state(&self, file: &str, state: VideoAudioState) {
        if self.defer(|| Deferred::VideoState(file.to_owned(), state)) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.set_video_state(file, state);
        }
    }

    fn seek_video_audio(&self, file: &str, ms: u32) {
        if self.defer(|| Deferred::VideoSeek(file.to_owned(), ms)) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.seek_video(&open.output, file, ms);
        }
    }

    fn stop_video_audio(&self, file: &str) {
        if self.defer(|| Deferred::StopVideo(file.to_owned())) {
            return;
        }
        if let Some(open) = self.open() {
            open.voices.stop_video(file);
        }
    }
}

/// Makes `$engine` an [`AudioEngine`](wolf_core::AudioEngine) that plays through the
/// [`SoundPlayer`](crate::sound::SoundPlayer) in its field `$player`.
#[macro_export]
macro_rules! forward_audio_engine {
    ($engine:ty, $player:ident) => {
        impl $crate::wolf_core::AudioEngine for $engine {
            fn take_errors(&self) -> Vec<String> {
                $crate::wolf_core::AudioEngine::take_errors(&self.$player)
            }
            fn active_sounds(&self) -> usize {
                $crate::wolf_core::AudioEngine::active_sounds(&self.$player)
            }
            fn play_sound(&self, sound: &$crate::wolf_core::SoundEffect) {
                $crate::wolf_core::AudioEngine::play_sound(&self.$player, sound);
            }
            fn play_bgm(&self, bgm: &$crate::wolf_core::BgmTrack) {
                $crate::wolf_core::AudioEngine::play_bgm(&self.$player, bgm);
            }
            fn set_bgm_level(&self, level: f32) {
                $crate::wolf_core::AudioEngine::set_bgm_level(&self.$player, level);
            }
            fn stop_bgm(&self) {
                $crate::wolf_core::AudioEngine::stop_bgm(&self.$player);
            }
            fn play_bgs(&self, channel: i32, bgs: &$crate::wolf_core::BgmTrack) {
                $crate::wolf_core::AudioEngine::play_bgs(&self.$player, channel, bgs);
            }
            fn set_bgs_level(&self, channel: i32, level: f32) {
                $crate::wolf_core::AudioEngine::set_bgs_level(&self.$player, channel, level);
            }
            fn stop_bgs(&self, channel: i32) {
                $crate::wolf_core::AudioEngine::stop_bgs(&self.$player, channel);
            }
            fn stop_sounds(&self, channel: Option<i32>) {
                $crate::wolf_core::AudioEngine::stop_sounds(&self.$player, channel);
            }
            fn play_video_audio(&self, video: &$crate::wolf_core::VideoAudio) {
                $crate::wolf_core::AudioEngine::play_video_audio(&self.$player, video);
            }
            fn set_video_audio_state(&self, file: &str, state: $crate::wolf_core::VideoAudioState) {
                $crate::wolf_core::AudioEngine::set_video_audio_state(&self.$player, file, state);
            }
            fn seek_video_audio(&self, file: &str, ms: u32) {
                $crate::wolf_core::AudioEngine::seek_video_audio(&self.$player, file, ms);
            }
            fn stop_video_audio(&self, file: &str) {
                $crate::wolf_core::AudioEngine::stop_video_audio(&self.$player, file);
            }
        }
    };
}
