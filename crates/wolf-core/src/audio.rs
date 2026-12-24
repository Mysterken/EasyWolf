//! Audio requests (sound effects, background music and background sounds),
//! the mixer that times them, and the platform trait that plays them. No
//! audio I/O happens here.
//!
//! Command 140 asks for music (BGM),
//! background sounds (BGS, one track per channel) and sound effects (SE).
//! The [`AudioMixer`] carries them out on an [`AudioEngine`] frame by frame
//! as Game.exe's sound object does in its frame update:
//! music fades in and out over `fade + 1` frames, sound effects
//! wait their delay, and stops reach a channel.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::database::{Databases, DbAddress, DbCell, DbKind};

/// System database type listing sound effects: file, volume %, pitch %.
pub const SE_LIST_TYPE: i32 = 3;
/// System database type listing background music: file, volume %, pitch %.
pub const BGM_LIST_TYPE: i32 = 1;
/// System database type listing background sounds: file, volume %, pitch %.
pub const BGS_LIST_TYPE: i32 = 2;
/// System database type of the map settings; one row per map ID.
pub const MAP_SETTINGS_TYPE: i32 = 0;
/// Map settings field "BGS Number (From List)".
const MAP_BGS_NUMBER_FIELD: i32 = 2;
/// Map settings field "BGS Filename (Number=-3)".
const MAP_BGS_FILE_FIELD: i32 = 6;
/// Map settings BGS number meaning "no change": the BGS playing goes on.
const BGS_NO_CHANGE: i32 = -2;
/// Fade frames of the BGS a map load starts or stops.
pub const MAP_BGS_FADE: i32 = 5;
/// Map settings "BGM Number (From List)" value meaning "use the BGM
/// filename field" (its name: "BGM Filename (Number=-3)").
pub const BGM_FROM_FILENAME: i32 = -3;

/// A sound effect to play once.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundEffect {
    /// Path relative to the `Data` directory, such as `SE/System_Get2_wolf.ogg`.
    pub file: String,
    /// Gain: `1.0` plays the file as is (WOLF's 100 %); the volume follows
    /// [`volume_gain`]'s curve.
    pub volume: f32,
    /// Playback speed: `1.0` is the file's own pitch (WOLF's 100 %).
    pub pitch: f32,
    /// `-1.0` left to `1.0` right.
    pub pan: f32,
    /// Frames before it plays (command 140 `int_args[1]` for sound
    /// effects; the editor's "Delay"): 0 plays on the frame asked.
    pub delay: u32,
    /// The channel a stop names (command 140 `int_args[6]`; 0 by default).
    pub channel: i32,
}

impl SoundEffect {
    /// The effect `file` at WOLF's `volume` / `pitch` percentages (gain up
    /// to 2, speed 0.5 to 2) and `pan` (`-1.0` to `1.0`), at once on
    /// channel 0.
    pub fn from_percents(file: String, volume: i32, pitch: i32, pan: f32) -> Self {
        Self {
            file,
            volume: volume_gain(volume, 2.0),
            pitch: percent(pitch, 2.0).max(0.5),
            pan,
            delay: 0,
            channel: 0,
        }
    }
}

/// A looping music track (BGM, or a BGS channel's sound).
#[derive(Debug, Clone, PartialEq)]
pub struct BgmTrack {
    /// The music file name.
    pub file: String,
    /// Gain factor, `1.0` at the file's own volume.
    pub volume: f32,
    /// Playback speed factor, `1.0` at the file's own speed.
    pub pitch: f32,
    /// `-1.0` left to `1.0` right (command 140 `int_args[7]`; the editor
    /// notes it does nothing for MIDI).
    pub pan: f32,
    /// Where playback starts, in ms (ticks for MIDI; `int_args[3]`).
    pub start: i32,
    /// Where the music loops back to, in ms; 0 takes the file's own loop
    /// tags ([`crate::audio_loop`]), else the whole file loops.
    pub loop_start: i32,
}

impl BgmTrack {
    /// `file` at WOLF's `volume` / `pitch` percentages (gain and speed up
    /// to 4), centered, from its start.
    pub fn from_percents(file: String, volume: i32, pitch: i32) -> Self {
        Self {
            file,
            volume: volume_gain(volume, 4.0),
            pitch: percent(pitch, 4.0),
            pan: 0.0,
            start: 0,
            loop_start: 0,
        }
    }
}

/// A music change asked for by an event (command 140) for the BGM or a BGS
/// channel. Percentages as the command gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BgmChange {
    /// Start (or replace) the track.
    Play {
        /// The sound file name.
        file: String,
        /// Volume in percent.
        volume: i32,
        /// Pitch in percent.
        pitch: i32,
        /// Fade-in frames (`int_args[1]`); the fade takes `fade + 1`
        /// frames.
        fade: i32,
        /// `int_args[3]`, ms (MIDI: ticks).
        start: i32,
        /// Where the music loops back to, in ms (`int_args[6]` or the file
        /// string's fourth line); 0 leaves it to the file's own loop tags.
        loop_start: i32,
        /// `int_args[7]`, -255 left .. 255 right.
        pan: i32,
    },
    /// Row -1 (`0xFFFF` in the header): fade out over `fade + 1` frames,
    /// then stop.
    Stop {
        /// Fade-out length in frames; the fade takes `fade + 1` frames.
        fade: i32,
    },
}

impl BgmChange {
    /// The track to play, or `None` to stop.
    pub fn track(&self) -> Option<BgmTrack> {
        match self {
            Self::Play {
                file,
                volume,
                pitch,
                start,
                loop_start,
                pan,
                ..
            } => Some(BgmTrack {
                pan: pan_factor(*pan),
                start: *start,
                loop_start: *loop_start,
                ..BgmTrack::from_percents(file.clone(), *volume, *pitch)
            }),
            Self::Stop { .. } => None,
        }
    }

    /// The frames of the fade (`int_args[1]`).
    pub fn fade(&self) -> i32 {
        match self {
            Self::Play { fade, .. } | Self::Stop { fade } => *fade,
        }
    }
}

/// What command 140 asks of the sound object, besides sound effects to
/// play ([`SoundEffect`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRequest {
    /// Play or stop the BGM.
    Bgm(BgmChange),
    /// Play or stop BGS channel `channel` (`int_args[8]`, 0 by default; a
    /// stop on -1 stops every channel).
    Bgs {
        /// The BGS channel number.
        channel: i32,
        /// The change to apply to that channel.
        change: BgmChange,
    },
    /// Stop the sound effects of `channel` (-1: all) after `delay` frames.
    StopSounds {
        /// The channel whose sounds stop (-1: all).
        channel: i32,
        /// Frames to wait before stopping.
        delay: u32,
    },
}

/// WOLF's pan, -255 (left) .. 255 (right), as `-1.0 ..= 1.0`.
#[allow(
    clippy::as_conversions,
    reason = "a pan is a few hundred at most, exact in an f32, and the result is clamped"
)]
pub fn pan_factor(pan: i32) -> f32 {
    (pan as f32 / 255.0).clamp(-1.0, 1.0)
}

/// The decoded sound track of a video picture, shared between the engine and the audio output.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoAudioClip {
    /// Frames per second of each channel.
    pub sample_rate: u32,
    /// Number of interleaved channels.
    pub channels: u16,
    /// The samples, channel-interleaved, each in `-1.0..=1.0`.
    pub samples: Arc<[f32]>,
}

/// How a video's sound plays, as the picture's playback controls (command 290 types 18 and 20)
/// set it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoAudioState {
    /// Whether the sound is held still (a speed of 0 or less pauses the video).
    pub paused: bool,
    /// Playback rate: `1.0` is the track's own speed, `2.0` twice as fast.
    pub speed: f32,
    /// Gain: `1.0` plays the track as is.
    pub volume: f32,
}

impl Default for VideoAudioState {
    fn default() -> Self {
        Self {
            paused: false,
            speed: 1.0,
            volume: 1.0,
        }
    }
}

/// The sound of a video picture to start.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoAudio {
    /// The video file the picture shows; the name later calls refer to the sound by.
    pub file: String,
    /// The track.
    pub clip: VideoAudioClip,
    /// Whether the track repeats (the video loops).
    pub looping: bool,
    /// Where the track starts, in milliseconds.
    pub start_ms: u32,
    /// The state it starts in.
    pub state: VideoAudioState,
}

/// What an [`AudioEngine`] was asked to do with the sound of videos.
#[derive(Debug, Clone, PartialEq)]
pub enum VideoAudioEvent {
    /// A track started (or replaced the one of the same file).
    Play(VideoAudio),
    /// A playing track's state changed.
    State {
        /// The video file.
        file: String,
        /// The new state.
        state: VideoAudioState,
    },
    /// A playing track jumped to a position.
    Seek {
        /// The video file.
        file: String,
        /// The position, in milliseconds.
        ms: u32,
    },
    /// A track stopped.
    Stop {
        /// The video file.
        file: String,
    },
}

/// Plays audio for the engine. Implementations decide how (or whether);
/// calls must not block. The music methods beyond the BGM's play / stop
/// have no-op defaults, for engines that do not play them.
pub trait AudioEngine {
    /// Plays one sound effect.
    fn play_sound(&self, sound: &SoundEffect);
    /// Replaces the playing track (if any) with `bgm`, looping.
    fn play_bgm(&self, bgm: &BgmTrack);
    /// Stops the BGM.
    fn stop_bgm(&self);
    /// The BGM's fade level, `0.0 ..= 1.0`, on top of its volume.
    fn set_bgm_level(&self, _level: f32) {}
    /// Replaces BGS channel `channel`'s track with `bgs`, looping.
    fn play_bgs(&self, _channel: i32, _bgs: &BgmTrack) {}
    /// BGS channel `channel`'s fade level.
    fn set_bgs_level(&self, _channel: i32, _level: f32) {}
    /// Stops BGS channel `_channel`.
    fn stop_bgs(&self, _channel: i32) {}
    /// Stops the sound effects playing on `channel` (`None`: all).
    fn stop_sounds(&self, _channel: Option<i32>) {}
    /// Sound effect voices still playing, for the diagnostic HUD.
    fn active_sounds(&self) -> usize {
        0
    }
    /// The files that could not be played (missing or undecodable) since the
    /// last call, one message each; the host records them as faults.
    fn take_errors(&self) -> Vec<String> {
        Vec::new()
    }
    /// Starts the sound of a video picture, replacing the one of the same file. Engines that do
    /// not play it keep this no-op.
    fn play_video_audio(&self, _video: &VideoAudio) {}
    /// Sets how the sound of the video `_file` plays now (pause, speed, volume).
    fn set_video_audio_state(&self, _file: &str, _state: VideoAudioState) {}
    /// Moves the sound of the video `_file` to `_ms` milliseconds.
    fn seek_video_audio(&self, _file: &str, _ms: u32) {}
    /// Stops the sound of the video `_file` at once.
    fn stop_video_audio(&self, _file: &str) {}
}

/// An [`AudioEngine`] that plays nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullAudio;

impl AudioEngine for NullAudio {
    fn play_sound(&self, _sound: &SoundEffect) {}
    fn play_bgm(&self, _bgm: &BgmTrack) {}
    fn stop_bgm(&self) {}
}

/// What a [`RecordingAudio`] was asked to do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioLog {
    /// Every sound effect played, in order.
    pub sounds: Vec<SoundEffect>,
    /// The track playing, if any.
    pub bgm: Option<BgmTrack>,
    /// Every track started, in order.
    pub bgm_history: Vec<BgmTrack>,
    /// Every BGM fade level set, in order.
    pub bgm_levels: Vec<f32>,
    /// The BGS tracks playing, by channel.
    pub bgs: BTreeMap<i32, BgmTrack>,
    /// Every BGS fade level set, `(channel, level)`, in order.
    pub bgs_levels: Vec<(i32, f32)>,
    /// Every sound effect stop, by channel (`None`: all).
    pub sound_stops: Vec<Option<i32>>,
    /// Every request for the sound of a video, in order.
    pub video_audio: Vec<VideoAudioEvent>,
}

/// An [`AudioEngine`] that plays nothing and records every request; clones
/// share one log, so a test can keep one while the engine owns another.
#[derive(Debug, Clone, Default)]
pub struct RecordingAudio {
    log: Rc<RefCell<AudioLog>>,
}

impl RecordingAudio {
    /// Creates an empty recorder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a copy of what has been recorded so far.
    pub fn log(&self) -> AudioLog {
        self.log.borrow().clone()
    }
}

impl AudioEngine for RecordingAudio {
    fn play_sound(&self, sound: &SoundEffect) {
        self.log.borrow_mut().sounds.push(sound.clone());
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let mut log = self.log.borrow_mut();
        log.bgm = Some(bgm.clone());
        log.bgm_history.push(bgm.clone());
    }

    fn stop_bgm(&self) {
        self.log.borrow_mut().bgm = None;
    }

    fn set_bgm_level(&self, level: f32) {
        self.log.borrow_mut().bgm_levels.push(level);
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        self.log.borrow_mut().bgs.insert(channel, bgs.clone());
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        self.log.borrow_mut().bgs_levels.push((channel, level));
    }

    fn stop_bgs(&self, channel: i32) {
        self.log.borrow_mut().bgs.remove(&channel);
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        self.log.borrow_mut().sound_stops.push(channel);
    }

    fn play_video_audio(&self, video: &VideoAudio) {
        let mut log = self.log.borrow_mut();
        log.video_audio.push(VideoAudioEvent::Play(video.clone()));
    }

    fn set_video_audio_state(&self, file: &str, state: VideoAudioState) {
        self.log
            .borrow_mut()
            .video_audio
            .push(VideoAudioEvent::State {
                file: file.to_owned(),
                state,
            });
    }

    fn seek_video_audio(&self, file: &str, ms: u32) {
        self.log
            .borrow_mut()
            .video_audio
            .push(VideoAudioEvent::Seek {
                file: file.to_owned(),
                ms,
            });
    }

    fn stop_video_audio(&self, file: &str) {
        self.log
            .borrow_mut()
            .video_audio
            .push(VideoAudioEvent::Stop {
                file: file.to_owned(),
            });
    }
}

/// A fade of a music channel's level: `from + (to − from) · step / total`
/// after each frame's step.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fade {
    from: f32,
    to: f32,
    step: i32,
    total: i32,
}

impl Fade {
    #[allow(
        clippy::as_conversions,
        reason = "`step` and `total` are frame counts, far below 2^24 so exact in an f32"
    )]
    fn level(&self) -> f32 {
        let total = self.total.max(1) as f32;
        self.from + (self.to - self.from) * self.step as f32 / total
    }
}

/// A playing music channel (the BGM or one BGS channel).
#[derive(Debug, Clone, PartialEq)]
struct Music {
    track: BgmTrack,
    level: f32,
    fade: Option<Fade>,
    /// Fading out to a stop.
    stopping: bool,
}

/// Which music channel a call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Bgm,
    Bgs(i32),
}

impl Channel {
    fn play(self, engine: &dyn AudioEngine, track: &BgmTrack) {
        match self {
            Self::Bgm => engine.play_bgm(track),
            Self::Bgs(channel) => engine.play_bgs(channel, track),
        }
    }

    fn set_level(self, engine: &dyn AudioEngine, level: f32) {
        match self {
            Self::Bgm => engine.set_bgm_level(level),
            Self::Bgs(channel) => engine.set_bgs_level(channel, level),
        }
    }

    fn stop(self, engine: &dyn AudioEngine) {
        match self {
            Self::Bgm => engine.stop_bgm(),
            Self::Bgs(channel) => engine.stop_bgs(channel),
        }
    }
}

/// A sound effect, or a stop, waiting for its delay.
#[derive(Debug, Clone, PartialEq)]
enum Cue {
    Play(SoundEffect),
    Stop(i32),
}

/// Times the requests of command 140 and carries them out on an
/// [`AudioEngine`] (Game.exe's sound object).
///
/// - Music: a track equal to the one playing is not started
///   again. Another track starts at level 0 and fades in over `fade + 1`
///   frames, the first step on the frame
///   asked; a stop fades the level out the same way, then stops. The level
///   is linear (provisional: the volume step's operands are not
///   all confirmed). BGS channels (`int_args[8]`) are independent; a stop on
///   channel -1 stops them all.
/// - Sound effects (queue): each
///   frame plays those whose delay is 0, then counts the others down, so a
///   delay of `n` plays `n` frames after the frame asked. A stop with a
///   delay waits in the same queue; without one it stops at once.
///
/// Call [`Self::tick`] once per frame, after the frame's requests.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioMixer {
    bgm: Option<Music>,
    bgs: BTreeMap<i32, Music>,
    queue: Vec<(u32, Cue)>,
}

impl AudioMixer {
    /// Creates an empty mixer with nothing playing.
    pub fn new() -> Self {
        Self::default()
    }

    /// The BGM playing (fading out included), if any.
    pub fn bgm(&self) -> Option<&BgmTrack> {
        self.bgm.as_ref().map(|music| &music.track)
    }

    /// The track of BGS channel `channel`, if any.
    pub fn bgs(&self, channel: i32) -> Option<&BgmTrack> {
        self.bgs.get(&channel).map(|music| &music.track)
    }

    /// Plays `track` as the BGM at full level at once, unless it is
    /// already playing (map music).
    pub fn play_bgm_now(&mut self, engine: &dyn AudioEngine, track: BgmTrack) {
        Self::start(&mut self.bgm, Channel::Bgm, engine, track, 0);
    }

    /// Queues `sound` for its delay.
    pub fn play_sound(&mut self, sound: SoundEffect) {
        self.queue.push((sound.delay, Cue::Play(sound)));
    }

    /// Carries out `request`.
    pub fn request(&mut self, engine: &dyn AudioEngine, request: AudioRequest) {
        match request {
            AudioRequest::Bgm(change) => {
                Self::change(&mut self.bgm, Channel::Bgm, engine, &change);
            }
            AudioRequest::Bgs {
                channel: -1,
                change: change @ BgmChange::Stop { .. },
            } => {
                let channels: Vec<i32> = self.bgs.keys().copied().collect();
                for channel in channels {
                    self.change_bgs(engine, channel, &change);
                }
            }
            AudioRequest::Bgs { channel, change } => self.change_bgs(engine, channel, &change),
            AudioRequest::StopSounds { channel, delay: 0 } => {
                engine.stop_sounds((channel != -1).then_some(channel));
            }
            AudioRequest::StopSounds { channel, delay } => {
                self.queue.push((delay, Cue::Stop(channel)));
            }
        }
    }

    /// Puts `engine` in line with this mixer after the mixer was replaced (a savestate's
    /// restore): what `previous` played is stopped, with the sound effects, then this mixer's
    /// music and background sounds start at their levels.
    pub fn restore_playback(&self, engine: &dyn AudioEngine, previous: &Self) {
        if previous.bgm.is_some() {
            engine.stop_bgm();
        }
        for &channel in previous.bgs.keys() {
            engine.stop_bgs(channel);
        }
        engine.stop_sounds(None);
        let playing = self.bgm.iter().map(|music| (Channel::Bgm, music)).chain(
            self.bgs
                .iter()
                .map(|(&channel, music)| (Channel::Bgs(channel), music)),
        );
        for (channel, music) in playing {
            channel.play(engine, &music.track);
            channel.set_level(engine, music.level);
        }
    }

    /// Stops everything at once, as a game that starts over does: the music, every
    /// background sound and sound effect, and the sounds still waiting for their delay.
    pub fn stop_all(&mut self, engine: &dyn AudioEngine) {
        Self::default().restore_playback(engine, self);
        *self = Self::default();
    }

    /// One frame: the sound effects whose delay is over play,
    /// the others count down; each fade takes a step.
    pub fn tick(&mut self, engine: &dyn AudioEngine) {
        let mut waiting = Vec::with_capacity(self.queue.len());
        for (delay, cue) in std::mem::take(&mut self.queue) {
            match (delay, cue) {
                (0, Cue::Play(sound)) => engine.play_sound(&sound),
                (0, Cue::Stop(channel)) => engine.stop_sounds((channel != -1).then_some(channel)),
                (delay, cue) => waiting.push((delay.saturating_sub(1), cue)),
            }
        }
        self.queue = waiting;
        Self::step(&mut self.bgm, Channel::Bgm, engine);
        let channels: Vec<i32> = self.bgs.keys().copied().collect();
        for channel in channels {
            let mut slot = self.bgs.remove(&channel);
            Self::step(&mut slot, Channel::Bgs(channel), engine);
            if let Some(music) = slot {
                self.bgs.insert(channel, music);
            }
        }
    }

    fn change_bgs(&mut self, engine: &dyn AudioEngine, channel: i32, change: &BgmChange) {
        let mut slot = self.bgs.remove(&channel);
        Self::change(&mut slot, Channel::Bgs(channel), engine, change);
        if let Some(music) = slot {
            self.bgs.insert(channel, music);
        }
    }

    fn change(
        slot: &mut Option<Music>,
        channel: Channel,
        engine: &dyn AudioEngine,
        change: &BgmChange,
    ) {
        match change.track() {
            Some(track) => Self::start(slot, channel, engine, track, change.fade()),
            None => {
                let Some(music) = slot.as_mut() else {
                    return;
                };
                music.stopping = true;
                music.fade = Some(Fade {
                    from: music.level,
                    to: 0.0,
                    step: 0,
                    total: change.fade().max(0).saturating_add(1),
                });
            }
        }
    }

    fn start(
        slot: &mut Option<Music>,
        channel: Channel,
        engine: &dyn AudioEngine,
        track: BgmTrack,
        fade: i32,
    ) {
        if let Some(music) = slot.as_mut()
            && music.track == track
            && !music.stopping
        {
            return;
        }
        let total = fade.max(0).saturating_add(1);
        // A fade of one frame reaches its level on the frame asked.
        let level = if total == 1 { 1.0 } else { 0.0 };
        channel.play(engine, &track);
        if level < 1.0 {
            channel.set_level(engine, level);
        }
        *slot = Some(Music {
            track,
            level,
            fade: (total > 1).then_some(Fade {
                from: 0.0,
                to: 1.0,
                step: 0,
                total,
            }),
            stopping: false,
        });
    }

    fn step(slot: &mut Option<Music>, channel: Channel, engine: &dyn AudioEngine) {
        let Some(music) = slot.as_mut() else {
            return;
        };
        let Some(fade) = music.fade.as_mut() else {
            return;
        };
        // `step < total` while a fade runs, so this stays below `i32::MAX`.
        fade.step = fade.step.saturating_add(1);
        music.level = fade.level();
        let done = fade.step >= fade.total;
        if done {
            music.fade = None;
        }
        if done && music.stopping {
            channel.stop(engine);
            *slot = None;
        } else {
            channel.set_level(engine, music.level);
        }
    }
}

/// WOLF's percentages as factors: `percent / 100`, clamped to `0..=max`.
#[allow(
    clippy::as_conversions,
    reason = "a percentage is a few hundred at most, exact in an f32, and the result is clamped"
)]
pub fn percent(value: i32, max: f32) -> f32 {
    (value as f32 / 100.0).clamp(0.0, max)
}

/// The gain of a volume of `value` %, clamped to `0..=max` before the curve: its
/// square root, `DxLib`'s volume curve (a volume of 2 % plays at 14 % of the
/// amplitude, not 2 %, which is how Game.exe's quiet footsteps stay audible). 100 % is
/// still the file as it is.
pub fn volume_gain(value: i32, max: f32) -> f32 {
    percent(value, max).sqrt()
}

/// The track map `map_id` plays: its map settings row in the system
/// database either names a file (`BGM_FROM_FILENAME`, "file\r\nvolume\r\n
/// pitch\r\n..." in the "BGM Filename" field) or a row of the BGM list.
/// `None` for other numbers (no change), missing rows or empty names.
pub fn map_bgm(databases: &Databases, map_id: u32) -> Option<BgmTrack> {
    let music = map_music(databases, map_id)?;
    Some(BgmTrack::from_percents(
        music.file,
        music.volume,
        music.pitch,
    ))
}

/// The music a map's settings name, percentages as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapMusic {
    /// The BGM file name, as written in the map settings.
    pub file: String,
    /// Volume in percent.
    pub volume: i32,
    /// Pitch in percent.
    pub pitch: i32,
    /// The BGM list row, or `None` for a file named in the settings.
    pub number: Option<i32>,
}

/// [`map_bgm`] with the list row and the percentages as written.
pub fn map_music(databases: &Databases, map_id: u32) -> Option<MapMusic> {
    let row = i32::try_from(map_id).ok()?;
    let number = match system_cell(databases, MAP_SETTINGS_TYPE, row, 1)? {
        DbCell::Int(n) => n,
        DbCell::Str(_) => return None,
    };
    let (file, volume, pitch) = if number == BGM_FROM_FILENAME {
        // The map load passes 100 % / 100 % to the file string's split.
        let DbCell::Str(spec) = system_cell(databases, MAP_SETTINGS_TYPE, row, 5)? else {
            return None;
        };
        let spec = parse_audio_spec(&spec)?;
        (
            spec.file,
            spec.volume.unwrap_or(100),
            spec.pitch.unwrap_or(100),
        )
    } else if number >= 0 {
        list_entry(databases, BGM_LIST_TYPE, number)?
    } else {
        return None;
    };
    (!file.is_empty()).then(|| MapMusic {
        file,
        volume,
        pitch,
        number: (number >= 0).then_some(number),
    })
}

/// What a map load does to the background sound, from the map settings'
/// "BGS Number" field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapBgs {
    /// "No change" (-2), or settings that say nothing: the BGS playing goes on.
    Keep,
    /// No BGS (-1, a list row that does not exist or has no file, or an empty
    /// file name): every BGS channel stops.
    Stop,
    /// Channel 0 plays this sound (the other channels stop).
    Play(MapMusic),
}

/// The background sound map `map_id` plays: its map settings row names a
/// row of the BGS list (`>= 0`), a file (`BGM_FROM_FILENAME`, -3: the "BGS
/// Filename" field, split like command 140's file string), no sound (-1 and
/// any other negative number) or no change (-2). A missing row, or a number
/// that is no integer, is [`MapBgs::Keep`] too: a game without that data
/// has nothing to change.
pub fn map_bgs(databases: &Databases, map_id: u32) -> MapBgs {
    let Ok(row) = i32::try_from(map_id) else {
        return MapBgs::Keep;
    };
    let Some(DbCell::Int(number)) =
        system_cell(databases, MAP_SETTINGS_TYPE, row, MAP_BGS_NUMBER_FIELD)
    else {
        return MapBgs::Keep;
    };
    let sound = match number {
        BGS_NO_CHANGE => return MapBgs::Keep,
        BGM_FROM_FILENAME => {
            match system_cell(databases, MAP_SETTINGS_TYPE, row, MAP_BGS_FILE_FIELD) {
                Some(DbCell::Str(spec)) => parse_audio_spec(&spec).map(|spec| {
                    (
                        spec.file,
                        spec.volume.unwrap_or(100),
                        spec.pitch.unwrap_or(100),
                    )
                }),
                _ => None,
            }
        }
        n if n >= 0 => list_entry(databases, BGS_LIST_TYPE, n),
        _ => None,
    };
    match sound {
        Some((file, volume, pitch)) if !file.is_empty() => MapBgs::Play(MapMusic {
            file,
            volume,
            pitch,
            number: (number >= 0).then_some(number),
        }),
        _ => MapBgs::Stop,
    }
}

/// System variable 95 once new music starts at `volume` %: a volume of 0
/// reads 100, whatever settings byte 39 says (Game.exe stores
/// the BGM row's volume field, 0 → 100, for every file;
/// a file by name plays from a row it
/// registers).
pub fn bgm_volume_percent(volume: i32) -> i32 {
    if volume == 0 { 100 } else { volume }
}

/// System variable 96 once new music starts at `pitch` %: 0 or less reads
/// 100 for audio files. MIDI takes only 0 to 100,
/// keeping a negative pitch, which is not modelled.
pub fn bgm_pitch_percent(pitch: i32) -> i32 {
    if pitch <= 0 { 100 } else { pitch }
}

/// The BGM list row map `map_id` plays, when its settings pick one from
/// the list (what command 124 reads as "Playing BGM Number (Only BGM
/// Selected from `SysDB`)"); `None` for a file name, no music, or a row the
/// list does not have.
pub fn map_bgm_number(databases: &Databases, map_id: u32) -> Option<i32> {
    let row = i32::try_from(map_id).ok()?;
    match system_cell(databases, MAP_SETTINGS_TYPE, row, 1)? {
        DbCell::Int(n) if n >= 0 && list_entry(databases, BGM_LIST_TYPE, n).is_some() => Some(n),
        _ => None,
    }
}

/// Row `n` of a system database sound list: `(file, volume %, pitch %)`.
/// A volume or pitch of 0 or less reads 100 (rows from v2.0x
/// editors keep the default as 0).
pub fn list_entry(databases: &Databases, list_type: i32, n: i32) -> Option<(String, i32, i32)> {
    let DbCell::Str(file) = system_cell(databases, list_type, n, 0)? else {
        return None;
    };
    let int = |field| match system_cell(databases, list_type, n, field) {
        Some(DbCell::Int(v)) if v > 0 => v,
        _ => 100,
    };
    Some((file, int(1), int(2)))
}

/// A sound file name and the settings its later lines give
/// ([`parse_audio_spec`]); `None` keeps the caller's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSpec {
    /// The sound file name.
    pub file: String,
    /// Line 1, in percent.
    pub volume: Option<i32>,
    /// Line 2, in percent.
    pub pitch: Option<i32>,
    /// Line 3: the loop start of music (where command 140 passes
    /// `int_args[6]`); not played by the engine.
    pub loop_start: Option<i32>,
}

/// A sound file string as Game.exe splits it, for
/// command 140's files and the map BGM filename field:
/// `"file\r\nvolume\r\npitch\r\nloop start"`.
///
/// Every `\r` is removed, then the string splits at `\n`: line 0 is the
/// file, unchanged (not trimmed); lines 1, 2 and 3, when present, replace
/// the volume, the pitch and the loop start with their `atoi` value (CRT
/// a word that is no number reads 0); the last line runs to
/// the string's end. `None` when Game.exe registers no file and returns
/// -1 (which command 140 plays as row -1, a stop): an empty string, or a
/// file name of 0 or 1 characters before the first `\n`. Not modelled:
/// the file name `INITIALIZE` (compared before the `\r`s go),
/// which stops every sound and returns -10, ending command 140.
pub fn parse_audio_spec(spec: &str) -> Option<AudioSpec> {
    let spec = spec.replace('\r', "");
    if spec.is_empty() {
        return None;
    }
    let mut lines = spec.splitn(4, '\n');
    let file = lines.next().unwrap_or_default();
    let mut number = || lines.next().map(atoi);
    let (volume, pitch, loop_start) = (number(), number(), number());
    if volume.is_some() && file.len() <= 1 {
        return None;
    }
    Some(AudioSpec {
        file: file.to_owned(),
        volume,
        pitch,
        loop_start,
    })
}

/// The sound effect a message's `\se[text]` plays (Game.exe's code `0x2a`),
/// at 100 % volume and pitch unless `text`
/// opens with a `<VOL=v,FREQ=f>` tag; `None` when it plays nothing.
///
/// The tag is read when `text` starts with `<`, holds `VOL=` or `FREQ=`,
/// is at least 5 bytes and holds a `>`: each of
/// `VOL=` and `FREQ=` found gives the `atoi` of what follows it,
/// and the file is what follows the first `>`. The file then
/// is split like command 140's ([`parse_audio_spec`]): an
/// empty file plays nothing. Not modelled: the error box for a missing file.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`at` and `close` are byte offsets of matches inside `text`, so adding the \
              match length (`tag.len()`, 1 for `>`) stays within `text.len()`"
)]
pub fn message_sound(text: &str) -> Option<SoundEffect> {
    let mut volume = FULL_PERCENT;
    let mut pitch = FULL_PERCENT;
    let mut file = text;
    let tagged = text.starts_with('<')
        && (text.contains(VOLUME_TAG) || text.contains(PITCH_TAG))
        && text.len() >= 5;
    if let Some(close) = text.find('>').filter(|_| tagged) {
        let after = |tag: &str| text.find(tag).map(|at| atoi(&text[at + tag.len()..]));
        volume = after(VOLUME_TAG).unwrap_or(volume);
        pitch = after(PITCH_TAG).unwrap_or(pitch);
        file = &text[close + 1..];
    }
    let spec = parse_audio_spec(file)?;
    Some(SoundEffect::from_percents(
        spec.file,
        spec.volume.unwrap_or(volume),
        spec.pitch.unwrap_or(pitch),
        0.0,
    ))
}

/// The tags of a message sound's volume and pitch.
const VOLUME_TAG: &str = "VOL=";
const PITCH_TAG: &str = "FREQ=";
/// A message sound's volume and pitch without a tag.
const FULL_PERCENT: i32 = 100;

/// The C runtime's `atoi`: leading white space, a sign, then decimal
/// digits up to the first other character; 0 without digits, clamped to
/// the `i32` range.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the fold is capped at 2^31, so `n * 10 + digit` is at most 2^35 in an i64, \
              `digit` is an ASCII digit so `digit - b'0'` cannot underflow, and the \
              negation is of a value at most 2^31"
)]
fn atoi(text: &str) -> i32 {
    let text = text.trim_start_matches([' ', '\t', '\n', '\x0B', '\x0C', '\r']);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i64, |n, digit| {
            (n * 10 + i64::from(digit - b'0')).min(i64::from(i32::MAX) + 1)
        });
    let value = if negative { -magnitude } else { magnitude };
    i32::try_from(value).unwrap_or(if negative { i32::MIN } else { i32::MAX })
}

pub(crate) fn system_cell(
    databases: &Databases,
    type_index: i32,
    data: i32,
    field: i32,
) -> Option<DbCell> {
    let address = DbAddress {
        type_name: None,
        type_index,
        data_name: None,
        data_index: data,
        field_name: None,
        field_index: field,
    };
    databases.get(DbKind::System, &address)
}

crate::savestate::codec::persist_struct!(Fade {
    from,
    to,
    step,
    total
});
crate::savestate::codec::persist_struct!(Music {
    track,
    level,
    fade,
    stopping
});
crate::savestate::codec::persist_enum!(Cue {
    0 => Play(sound),
    1 => Stop(channel),
});
crate::savestate::codec::persist_struct!(AudioMixer { bgm, bgs, queue });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_system_database;
    use pretty_assertions::assert_eq;

    fn databases() -> Databases {
        Databases {
            system: Some(test_system_database().into()),
            ..Databases::default()
        }
    }

    fn spec(
        file: &str,
        volume: Option<i32>,
        pitch: Option<i32>,
        loop_start: Option<i32>,
    ) -> Option<AudioSpec> {
        Some(AudioSpec {
            file: file.to_owned(),
            volume,
            pitch,
            loop_start,
        })
    }

    #[test]
    fn message_sounds_read_their_volume_and_pitch_tag() {
        // `<VOL=v,FREQ=f>` before the file, 100 % without it.
        let sound = |text: &str| message_sound(text).map(|s| (s.file, s.volume, s.pitch));
        assert_eq!(sound("SE/a.ogg"), Some(("SE/a.ogg".to_owned(), 1.0, 1.0)));
        assert_eq!(
            sound("<VOL=50,FREQ=150>SE/a.ogg"),
            Some(("SE/a.ogg".to_owned(), volume_gain(50, 2.0), 1.5))
        );
        assert_eq!(
            sound("<FREQ=80>SE/a.ogg"),
            Some(("SE/a.ogg".to_owned(), 1.0, 0.8))
        );
        // No `>`, or neither tag: the whole text is the file.
        assert_eq!(
            sound("<VOL=50 SE/a.ogg"),
            Some(("<VOL=50 SE/a.ogg".to_owned(), 1.0, 1.0))
        );
        assert_eq!(
            sound("<x>SE/a.ogg"),
            Some(("<x>SE/a.ogg".to_owned(), 1.0, 1.0))
        );
        // No file: nothing plays.
        assert_eq!(sound(""), None);
        assert_eq!(sound("<VOL=50>"), None);
    }

    #[test]
    fn parses_audio_specs() {
        // Sample Game map settings, "Dungeon".
        assert_eq!(
            parse_audio_spec("BGM/Dungeon02_Koya.mid\r\n80\r\n100\r\n0"),
            spec("BGM/Dungeon02_Koya.mid", Some(80), Some(100), Some(0))
        );
        assert_eq!(
            parse_audio_spec("BGM/a.ogg"),
            spec("BGM/a.ogg", None, None, None)
        );
        // The last line runs to the end; every `\r` goes, even mid-line.
        assert_eq!(
            parse_audio_spec("SE/a.ogg\r\n80"),
            spec("SE/a.ogg", Some(80), None, None)
        );
        assert_eq!(
            parse_audio_spec("SE/a\r.ogg\n 70x\n-5\n12\n99"),
            spec("SE/a.ogg", Some(70), Some(-5), Some(12))
        );
        // `atoi`: no number reads 0; no trimming of the file name.
        assert_eq!(
            parse_audio_spec(" x \r\nloud\r\n"),
            spec(" x ", Some(0), Some(0), None)
        );
        // Nothing plays: empty, or a name of 0 / 1 characters on a line
        // of its own.
        assert_eq!(parse_audio_spec(""), None);
        assert_eq!(parse_audio_spec("\r"), None);
        assert_eq!(parse_audio_spec("\n80"), None);
        assert_eq!(parse_audio_spec("x\r\n80"), None);
        assert_eq!(parse_audio_spec("x"), spec("x", None, None, None));
    }

    #[test]
    fn atoi_clamps_and_stops_at_the_first_other_character() {
        assert_eq!(atoi("  +42abc"), 42);
        assert_eq!(atoi("-0"), 0);
        assert_eq!(atoi("99999999999"), i32::MAX);
        assert_eq!(atoi("-99999999999"), i32::MIN);
        assert_eq!(atoi("-2147483648"), i32::MIN);
        assert_eq!(atoi("- 1"), 0);
        assert_eq!(atoi(""), 0);
    }

    fn bgs_databases() -> Databases {
        use crate::test_support::test_system_database_with_bgs;
        Databases {
            system: Some(
                test_system_database_with_bgs(
                    &[
                        (-2, ""),
                        (-1, ""),
                        (1, ""),
                        (-3, "SE/[SE]ka.ogg\r\n70\r\n90"),
                        (-3, ""),
                        (7, ""),
                    ],
                    &[("BGS/Rain.ogg", 80, 100), ("BGS/Wind.ogg", 0, 0)],
                )
                .into(),
            ),
            ..Databases::default()
        }
    }

    #[test]
    fn a_map_load_keeps_stops_or_plays_the_background_sound() {
        let dbs = bgs_databases();
        // -2: no change.
        assert_eq!(map_bgs(&dbs, 0), MapBgs::Keep);
        // -1, or any other negative number: none.
        assert_eq!(map_bgs(&dbs, 1), MapBgs::Stop);
        // A list row, its 0 levels reading 100.
        assert_eq!(
            map_bgs(&dbs, 2),
            MapBgs::Play(MapMusic {
                file: "BGS/Wind.ogg".to_owned(),
                volume: 100,
                pitch: 100,
                number: Some(1),
            })
        );
        // -3: the file field, split like command 140's string.
        assert_eq!(
            map_bgs(&dbs, 3),
            MapBgs::Play(MapMusic {
                file: "SE/[SE]ka.ogg".to_owned(),
                volume: 70,
                pitch: 90,
                number: None,
            })
        );
        // An empty file field, and a row the list does not have, stop it.
        assert_eq!(map_bgs(&dbs, 4), MapBgs::Stop);
        assert_eq!(map_bgs(&dbs, 5), MapBgs::Stop);
        // No row for the map, or no system database: nothing to change.
        assert_eq!(map_bgs(&dbs, 9), MapBgs::Keep);
        assert_eq!(map_bgs(&Databases::default(), 0), MapBgs::Keep);
        // A game whose map settings stop short of the BGS field, as the shared test database's
        // BGS list is empty: row 0 does not exist, so it stops.
        assert_eq!(map_bgs(&databases(), 1), MapBgs::Stop);
    }

    #[test]
    fn resolves_map_bgm_from_filename_or_list() {
        let dbs = databases();
        // Map 0: number -3, the filename field.
        assert_eq!(
            map_bgm(&dbs, 0),
            Some(BgmTrack {
                file: "BGM/Field01_Juno.mid".to_owned(),
                volume: 1.0,
                pitch: 1.0,
                pan: 0.0,
                start: 0,
                loop_start: 0,
            })
        );
        // Map 1: list row 1 (110 %, 90 %).
        assert_eq!(
            map_bgm(&dbs, 1),
            Some(BgmTrack {
                file: "BGM/Battle.ogg".to_owned(),
                volume: volume_gain(110, 4.0),
                pitch: 0.9,
                pan: 0.0,
                start: 0,
                loop_start: 0,
            })
        );
        // Map 2: -1, no change; map 9: no row; no system database.
        assert_eq!(map_bgm(&dbs, 2), None);
        assert_eq!(map_bgm(&dbs, 9), None);
        assert_eq!(map_bgm(&Databases::default(), 0), None);
        // Only a list row has a number.
        assert_eq!(map_bgm_number(&dbs, 0), None);
        assert_eq!(map_bgm_number(&dbs, 1), Some(1));
        assert_eq!(map_bgm_number(&dbs, 2), None);
        assert_eq!(map_bgm_number(&Databases::default(), 0), None);
    }

    #[test]
    fn reads_sound_list_entries() {
        let dbs = databases();
        assert_eq!(
            list_entry(&dbs, SE_LIST_TYPE, 1),
            Some(("SystemFile/SE_Cursor.ogg".to_owned(), 50, 120))
        );
        assert_eq!(list_entry(&dbs, SE_LIST_TYPE, 7), None);
    }

    #[test]
    fn sound_list_entries_read_non_positive_settings_as_full() {
        // A v2.0x row left at the editor's default stores 0/0, which
        // Game.exe plays at 100 %.
        let dbs = databases();
        assert_eq!(
            list_entry(&dbs, SE_LIST_TYPE, 2),
            Some(("SystemFile/SE_Legacy.ogg".to_owned(), 100, 100))
        );
        assert_eq!(percent(250, 2.0), 2.0);
        assert_eq!(percent(-5, 2.0), 0.0);
    }

    #[test]
    fn volumes_follow_the_square_root_curve() {
        // A footstep played at 2 % has 14 % of the amplitude.
        assert!((volume_gain(2, 2.0) - 0.141_421).abs() < 1e-5);
        assert_eq!(volume_gain(100, 2.0), 1.0);
        assert_eq!(volume_gain(0, 2.0), 0.0);
        assert_eq!(volume_gain(-5, 2.0), 0.0);
        assert_eq!(
            volume_gain(400, 2.0),
            2.0_f32.sqrt(),
            "held to the maximum first"
        );
        let effect = SoundEffect::from_percents("SE/step.ogg".to_owned(), 25, 150, 0.0);
        assert_eq!(
            (effect.volume, effect.pitch),
            (0.5, 1.5),
            "the pitch stays linear"
        );
        assert_eq!(
            BgmTrack::from_percents("BGM/a.ogg".to_owned(), 25, 100).volume,
            0.5
        );
    }

    #[test]
    fn recording_audio_shares_its_log() {
        let audio = RecordingAudio::new();
        let engine: Box<dyn AudioEngine> = Box::new(audio.clone());
        let sound = SoundEffect::from_percents("SE/a.ogg".to_owned(), 100, 100, 0.0);
        let track = BgmTrack::from_percents("BGM/b.ogg".to_owned(), 80, 100);
        engine.play_sound(&sound);
        engine.play_bgm(&track);
        let log = audio.log();
        assert_eq!(
            (log.sounds, log.bgm.clone()),
            (vec![sound], Some(track.clone()))
        );
        engine.stop_bgm();
        assert_eq!(audio.log().bgm, None);
        assert_eq!(audio.log().bgm_history, vec![track]);
    }

    fn play(file: &str, fade: i32) -> BgmChange {
        BgmChange::Play {
            file: file.to_owned(),
            volume: 100,
            pitch: 100,
            fade,
            start: 0,
            loop_start: 0,
            pan: 0,
        }
    }

    #[test]
    fn music_fades_in_and_out_over_fade_plus_one_frames() {
        let audio = RecordingAudio::new();
        let mut mixer = AudioMixer::new();
        // Fade 3: 4 steps, the first on the frame asked.
        mixer.request(&audio, AudioRequest::Bgm(play("BGM/a.ogg", 3)));
        for _ in 0..5 {
            mixer.tick(&audio);
        }
        let log = audio.log();
        assert_eq!(log.bgm.as_ref().map(|t| t.file.as_str()), Some("BGM/a.ogg"));
        assert_eq!(log.bgm_levels, [0.0, 0.25, 0.5, 0.75, 1.0]);
        // The same track again is not restarted.
        mixer.request(&audio, AudioRequest::Bgm(play("BGM/a.ogg", 3)));
        assert_eq!(audio.log().bgm_history.len(), 1);
        // A stop over 1 frame: 2 steps, then the track stops.
        mixer.request(&audio, AudioRequest::Bgm(BgmChange::Stop { fade: 1 }));
        mixer.tick(&audio);
        assert_eq!(audio.log().bgm_levels.last(), Some(&0.5));
        assert!(audio.log().bgm.is_some());
        mixer.tick(&audio);
        assert_eq!(audio.log().bgm, None);
        assert_eq!(mixer.bgm(), None);
        // Without a fade a track plays at full level at once.
        mixer.request(&audio, AudioRequest::Bgm(play("BGM/b.ogg", 0)));
        mixer.tick(&audio);
        assert_eq!(audio.log().bgm_levels.len(), 6, "no level set");
        mixer.request(&audio, AudioRequest::Bgm(BgmChange::Stop { fade: 0 }));
        mixer.tick(&audio);
        assert_eq!(audio.log().bgm, None, "stopped on the frame asked");
    }

    #[test]
    fn background_sound_channels_are_independent() {
        let audio = RecordingAudio::new();
        let mut mixer = AudioMixer::new();
        let bgs = |channel, change| AudioRequest::Bgs { channel, change };
        mixer.request(&audio, bgs(0, play("BGS/rain.ogg", 0)));
        mixer.request(&audio, bgs(2, play("BGS/river.ogg", 0)));
        mixer.request(&audio, AudioRequest::Bgm(play("BGM/a.ogg", 0)));
        mixer.tick(&audio);
        let files = |log: &AudioLog| -> Vec<(i32, String)> {
            log.bgs.iter().map(|(&c, t)| (c, t.file.clone())).collect()
        };
        assert_eq!(
            files(&audio.log()),
            [(0, "BGS/rain.ogg".into()), (2, "BGS/river.ogg".into())]
        );
        // Stopping channel 2 leaves channel 0 and the BGM.
        mixer.request(&audio, bgs(2, BgmChange::Stop { fade: 0 }));
        mixer.tick(&audio);
        assert_eq!(files(&audio.log()), [(0, "BGS/rain.ogg".into())]);
        assert!(audio.log().bgm.is_some());
        // Channel -1 stops every channel.
        mixer.request(&audio, bgs(5, play("BGS/wind.ogg", 0)));
        mixer.request(&audio, bgs(-1, BgmChange::Stop { fade: 0 }));
        mixer.tick(&audio);
        assert!(audio.log().bgs.is_empty());
        assert_eq!(mixer.bgs(0), None);
        assert!(audio.log().bgm.is_some());
    }

    #[test]
    fn sound_effects_wait_their_delay_and_stops_name_channels() {
        let audio = RecordingAudio::new();
        let mut mixer = AudioMixer::new();
        let effect = |file: &str, delay| SoundEffect {
            delay,
            channel: 1,
            ..SoundEffect::from_percents(file.to_owned(), 100, 100, 0.0)
        };
        mixer.play_sound(effect("SE/now.ogg", 0));
        mixer.play_sound(effect("SE/later.ogg", 2));
        let mut played = Vec::new();
        for _ in 0..3 {
            mixer.tick(&audio);
            played.push(audio.log().sounds.len());
        }
        // Delay 2 plays two frames after the frame asked.
        assert_eq!(played, [1, 1, 2]);
        mixer.request(
            &audio,
            AudioRequest::StopSounds {
                channel: 1,
                delay: 0,
            },
        );
        mixer.request(
            &audio,
            AudioRequest::StopSounds {
                channel: -1,
                delay: 1,
            },
        );
        assert_eq!(audio.log().sound_stops, [Some(1)], "at once");
        mixer.tick(&audio);
        mixer.tick(&audio);
        assert_eq!(audio.log().sound_stops, [Some(1), None]);
    }
}
