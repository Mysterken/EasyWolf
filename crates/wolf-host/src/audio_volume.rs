//! The player's volume sliders in front of any [`AudioEngine`].
//!
//! [`scaled`] wraps a platform's audio so that sound effects play at `master x se`, the BGM
//! at `master x bgm` and every BGS channel at `master x bgs` (the BGS slider follows the BGM one
//! until system variable 101 moves it). The wrapper knows no platform: it only
//! changes the volumes it hands down and the fade levels it forwards, so the same code serves the
//! desktop, Android and the browser.
//!
//! A sound effect is short, so its volume is fixed when it starts. Music is long: its volume is
//! baked into the track when it starts, and a later change of the sliders reaches the track that
//! is already playing through its fade level, which every platform multiplies with the volume.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use wolf_core::{AudioEngine, BgmTrack, SoundEffect, SpeechRequest, VideoAudio, VideoAudioState};

use crate::settings::PlayerSettings;
use crate::speech::SpeechEngine;

/// Music is started at no less than this factor, so a track that starts muted can still be
/// raised later: the level then carries `scale / FLOOR` instead of a division by zero.
const FLOOR: f32 = 0.01;

/// The three sliders as gain factors, `0.0 ..= 1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volumes {
    /// The master slider, applied to music and effects.
    pub master: f32,
    /// The music slider.
    pub bgm: f32,
    /// The background sound slider (system variable 101); it starts at the music slider.
    pub bgs: f32,
    /// The sound effects slider.
    pub se: f32,
}

impl Volumes {
    /// Full volume on all three.
    pub const FULL: Self = Self {
        master: 1.0,
        bgm: 1.0,
        bgs: 1.0,
        se: 1.0,
    };

    /// The sliders of `settings`: percent `0..=100` as `0.0 ..= 1.0`.
    pub fn from_settings(settings: &PlayerSettings) -> Self {
        let factor = |percent: u32| percent.min(100) as f32 / 100.0;
        Self {
            master: factor(settings.master_volume),
            bgm: factor(settings.bgm_volume),
            bgs: factor(settings.bgm_volume),
            se: factor(settings.se_volume),
        }
    }

    /// What the BGM plays at: `master x bgm`.
    pub fn music(self) -> f32 {
        self.master * self.bgm
    }

    /// What every BGS channel plays at: `master x bgs`.
    pub fn bgs(self) -> f32 {
        self.master * self.bgs
    }

    /// What sound effects play at: `master x se`.
    pub fn effects(self) -> f32 {
        self.master * self.se
    }
}

/// A music channel as the wrapper last started and faded it.
#[derive(Debug, Clone, Copy)]
struct Playing {
    /// The factor the track's volume was multiplied by when it started.
    baked: f32,
    /// The fade level the game last asked for.
    fade: f32,
}

impl Playing {
    /// The track starting at the music factor `scale`.
    fn start(scale: f32) -> Self {
        Self {
            baked: scale.max(FLOOR),
            fade: 1.0,
        }
    }

    /// The level to give the platform now that the music factor is `scale`: the game's fade,
    /// scaled by how far the factor has moved since the volume was baked in.
    fn level(&self, scale: f32) -> f32 {
        self.fade * (scale / self.baked)
    }
}

struct Shared {
    inner: Box<dyn AudioEngine>,
    volumes: Cell<Volumes>,
    bgm: Cell<Option<Playing>>,
    bgs: RefCell<BTreeMap<i32, Playing>>,
}

/// Changes the volumes of the audio [`scaled`] returned, from the front end that owns the
/// settings.
#[derive(Clone)]
pub struct VolumeHandle {
    shared: Rc<Shared>,
}

impl std::fmt::Debug for VolumeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumeHandle")
            .field("volumes", &self.shared.volumes.get())
            .finish()
    }
}

impl VolumeHandle {
    /// Returns the sliders as they stand.
    pub fn volumes(&self) -> Volumes {
        self.shared.volumes.get()
    }

    /// Sets the sliders. The music that is playing follows at once; effects already playing keep
    /// the volume they started with.
    pub fn set(&self, volumes: Volumes) {
        let shared = &self.shared;
        if shared.volumes.get() == volumes {
            return;
        }
        shared.volumes.set(volumes);
        if let Some(playing) = shared.bgm.get() {
            shared.inner.set_bgm_level(playing.level(volumes.music()));
        }
        for (channel, playing) in shared.bgs.borrow().iter() {
            shared
                .inner
                .set_bgs_level(*channel, playing.level(volumes.bgs()));
        }
    }
}

/// `inner` with the player's volumes in front of it, and the handle that changes them.
pub fn scaled(
    inner: Box<dyn AudioEngine>,
    volumes: Volumes,
) -> (Box<dyn AudioEngine>, VolumeHandle) {
    let shared = Rc::new(Shared {
        inner,
        volumes: Cell::new(volumes),
        bgm: Cell::new(None),
        bgs: RefCell::new(BTreeMap::new()),
    });
    (
        Box::new(ScaledAudio {
            shared: shared.clone(),
        }),
        VolumeHandle { shared },
    )
}

struct ScaledAudio {
    shared: Rc<Shared>,
}

/// The player's master volume for the synthetic voice, shared with the owner
/// of the settings. It stands apart from [`VolumeHandle`], which keeps the
/// audio engine alive and is made anew with each one.
///
/// The SE volume is not part of it: it is system variable 102, by which
/// command 122 has already scaled a request that has no `/ABS`.
#[derive(Debug, Clone)]
pub struct SpeechGain(Rc<Cell<f32>>);

impl SpeechGain {
    /// The gain of `volumes`.
    pub fn new(volumes: Volumes) -> Self {
        Self(Rc::new(Cell::new(volumes.master)))
    }

    /// Follows the sliders; the next utterance has the new gain.
    pub fn set(&self, volumes: Volumes) {
        self.0.set(volumes.master);
    }

    /// `request` at the player's volume; one with `/ABS` is left as it is.
    fn apply<'a>(&self, request: &SpeechRequest<'a>) -> SpeechRequest<'a> {
        if request.absolute {
            return *request;
        }
        let volume = f64::from(request.volume.unwrap_or(100)) * f64::from(self.0.get());
        // A float cast saturates at the ends of `i32`.
        #[allow(clippy::cast_possible_truncation)]
        let volume = volume.round() as i32;
        SpeechRequest {
            volume: Some(volume),
            ..*request
        }
    }
}

/// `inner` with the player's volumes in front of it, as `gain` has them.
pub fn scaled_speech(inner: Box<dyn SpeechEngine>, gain: SpeechGain) -> Box<dyn SpeechEngine> {
    Box::new(ScaledSpeech { inner, gain })
}

#[derive(Debug)]
struct ScaledSpeech {
    inner: Box<dyn SpeechEngine>,
    gain: SpeechGain,
}

impl SpeechEngine for ScaledSpeech {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.inner.speak(&self.gain.apply(request))
    }

    fn cancel(&self) {
        self.inner.cancel();
    }
}

/// `track` with its volume multiplied by `baked`.
fn baked_track(track: &BgmTrack, baked: f32) -> BgmTrack {
    BgmTrack {
        volume: track.volume * baked,
        ..track.clone()
    }
}

impl AudioEngine for ScaledAudio {
    fn play_sound(&self, sound: &SoundEffect) {
        let scale = self.shared.volumes.get().effects();
        self.shared.inner.play_sound(&SoundEffect {
            volume: sound.volume * scale,
            ..sound.clone()
        });
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        let scale = self.shared.volumes.get().music();
        let playing = Playing::start(scale);
        self.shared.bgm.set(Some(playing));
        self.shared.inner.play_bgm(&baked_track(bgm, playing.baked));
        // Only a track started below the floor needs a level of its own; the game's fade-in
        // follows with its own levels.
        if scale < FLOOR {
            self.shared.inner.set_bgm_level(playing.level(scale));
        }
    }

    fn stop_bgm(&self) {
        self.shared.bgm.set(None);
        self.shared.inner.stop_bgm();
    }

    fn set_bgm_level(&self, level: f32) {
        let scale = self.shared.volumes.get().music();
        let mut playing = self.shared.bgm.get().unwrap_or(Playing::start(scale));
        playing.fade = level;
        self.shared.bgm.set(Some(playing));
        self.shared.inner.set_bgm_level(playing.level(scale));
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        let scale = self.shared.volumes.get().bgs();
        let playing = Playing::start(scale);
        self.shared.bgs.borrow_mut().insert(channel, playing);
        self.shared
            .inner
            .play_bgs(channel, &baked_track(bgs, playing.baked));
        if scale < FLOOR {
            self.shared
                .inner
                .set_bgs_level(channel, playing.level(scale));
        }
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        let scale = self.shared.volumes.get().bgs();
        let mut channels = self.shared.bgs.borrow_mut();
        let playing = channels.entry(channel).or_insert(Playing::start(scale));
        playing.fade = level;
        let level = playing.level(scale);
        drop(channels);
        self.shared.inner.set_bgs_level(channel, level);
    }

    fn stop_bgs(&self, channel: i32) {
        self.shared.bgs.borrow_mut().remove(&channel);
        self.shared.inner.stop_bgs(channel);
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        self.shared.inner.stop_sounds(channel);
    }

    fn active_sounds(&self) -> usize {
        self.shared.inner.active_sounds()
    }

    fn take_errors(&self) -> Vec<String> {
        self.shared.inner.take_errors()
    }

    fn play_video_audio(&self, video: &VideoAudio) {
        let scale = self.shared.volumes.get().effects();
        self.shared.inner.play_video_audio(&VideoAudio {
            state: scaled_video_state(video.state, scale),
            ..video.clone()
        });
    }

    fn set_video_audio_state(&self, file: &str, state: VideoAudioState) {
        let scale = self.shared.volumes.get().effects();
        self.shared
            .inner
            .set_video_audio_state(file, scaled_video_state(state, scale));
    }

    fn seek_video_audio(&self, file: &str, ms: u32) {
        self.shared.inner.seek_video_audio(file, ms);
    }

    fn stop_video_audio(&self, file: &str) {
        self.shared.inner.stop_video_audio(file);
    }
}

/// `state` with its volume multiplied by the effects factor `scale`; a video's sound is
/// started and re-set like a sound effect, so its volume is fixed at each call.
fn scaled_video_state(state: VideoAudioState, scale: f32) -> VideoAudioState {
    VideoAudioState {
        volume: state.volume * scale,
        ..state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::{RecordingAudio, VideoAudioEvent};

    fn sound(volume: f32) -> SoundEffect {
        SoundEffect {
            volume,
            ..SoundEffect::from_percents("SE/a.ogg".to_owned(), 100, 100, 0.0)
        }
    }

    fn track(volume: f32) -> BgmTrack {
        BgmTrack {
            volume,
            ..BgmTrack::from_percents("BGM/a.ogg".to_owned(), 100, 100)
        }
    }

    fn volumes(master: u32, bgm: u32, se: u32) -> Volumes {
        Volumes::from_settings(&PlayerSettings {
            master_volume: master,
            bgm_volume: bgm,
            se_volume: se,
            ..PlayerSettings::default()
        })
    }

    fn setup(volumes: Volumes) -> (Box<dyn AudioEngine>, VolumeHandle, RecordingAudio) {
        let recording = RecordingAudio::new();
        let (audio, handle) = scaled(Box::new(recording.clone()), volumes);
        (audio, handle, recording)
    }

    #[test]
    fn volumes_follow_the_settings_in_percent() {
        let v = volumes(50, 80, 20);
        assert_eq!((v.master, v.bgm, v.se), (0.5, 0.8, 0.2));
        assert_eq!(v.bgs, 0.8);
        assert_eq!(v.music(), 0.5 * 0.8);
        assert_eq!(v.effects(), 0.5 * 0.2);
        assert_eq!(
            Volumes::from_settings(&PlayerSettings::default()),
            Volumes::FULL
        );
        // A value past the range cannot make the music louder than the file.
        assert_eq!(volumes(400, 100, 100).master, 1.0);
    }

    #[test]
    fn bgs_has_its_own_slider_that_defaults_to_the_music_one() {
        let v = volumes(50, 80, 20);
        assert_eq!(
            v.bgs, v.bgm,
            "from_settings starts the BGS at the BGM slider"
        );
        assert_eq!(v.bgs(), 0.5 * 0.8);
        let split = Volumes { bgs: 0.2, ..v };
        assert_eq!(split.music(), 0.5 * 0.8);
        assert_eq!(split.bgs(), 0.5 * 0.2);
        assert_eq!(Volumes::FULL.bgs, 1.0);
    }

    #[test]
    fn bgs_plays_at_master_times_bgs_while_bgm_keeps_master_times_bgm() {
        let split = Volumes {
            master: 0.5,
            bgm: 1.0,
            bgs: 0.2,
            se: 1.0,
        };
        let (audio, handle, recording) = setup(split);
        audio.play_bgm(&track(1.0));
        audio.play_bgs(1, &track(1.0));
        let log = recording.log();
        assert!((log.bgm.unwrap().volume - 0.5).abs() < 1e-6);
        assert!((log.bgs[&1].volume - 0.1).abs() < 1e-6);
        // Raising only the BGS slider moves the BGS channel and leaves the BGM alone.
        handle.set(Volumes { bgs: 0.4, ..split });
        let log = recording.log();
        assert_eq!(
            log.bgm_levels,
            vec![1.0],
            "the BGM stays at the level it was baked at"
        );
        assert_eq!(log.bgs_levels.len(), 1);
        assert!(
            (log.bgs_levels[0].1 - 2.0).abs() < 1e-6,
            "{:?}",
            log.bgs_levels
        );
        // A BGS fade is forwarded under the BGS factor.
        audio.set_bgs_level(1, 0.5);
        let level = recording.log().bgs_levels.last().unwrap().1;
        assert!((level - 1.0).abs() < 1e-6, "{level}");
    }

    #[test]
    fn sound_effects_play_at_master_times_se() {
        let (audio, _handle, recording) = setup(volumes(50, 10, 40));
        audio.play_sound(&sound(1.0));
        audio.play_sound(&sound(2.0));
        let played = recording.log().sounds;
        assert_eq!(played.len(), 2);
        assert!((played[0].volume - 0.2).abs() < 1e-6);
        assert!((played[1].volume - 0.4).abs() < 1e-6);
        assert_eq!(played[0].file, "SE/a.ogg");
    }

    #[test]
    fn music_starts_at_master_times_bgm() {
        let (audio, _handle, recording) = setup(volumes(50, 80, 100));
        audio.play_bgm(&track(1.0));
        let bgm = recording.log().bgm.expect("the track");
        assert!((bgm.volume - 0.4).abs() < 1e-6);
        // Nothing but the track: a normal volume needs no level of its own.
        assert!(recording.log().bgm_levels.is_empty());
    }

    #[test]
    fn full_volume_changes_nothing_the_game_asked_for() {
        let (audio, _handle, recording) = setup(Volumes::FULL);
        audio.play_sound(&sound(1.5));
        audio.play_bgm(&track(0.7));
        audio.set_bgm_level(0.25);
        audio.play_bgs(2, &track(0.3));
        audio.set_bgs_level(2, 0.5);
        let log = recording.log();
        assert_eq!(log.sounds[0].volume, 1.5);
        assert_eq!(log.bgm.unwrap().volume, 0.7);
        assert_eq!(log.bgm_levels, vec![0.25]);
        assert_eq!(log.bgs[&2].volume, 0.3);
        assert_eq!(log.bgs_levels, vec![(2, 0.5)]);
    }

    #[test]
    fn a_slider_moved_during_playback_reaches_the_playing_music() {
        let (audio, handle, recording) = setup(Volumes::FULL);
        audio.play_bgm(&track(1.0));
        audio.play_bgs(1, &track(1.0));
        handle.set(volumes(50, 100, 100));
        assert_eq!(recording.log().bgm_levels, vec![0.5]);
        assert_eq!(recording.log().bgs_levels, vec![(1, 0.5)]);
        handle.set(volumes(50, 50, 100));
        assert_eq!(recording.log().bgm_levels, vec![0.5, 0.25]);
        // Setting the same volumes again is silent.
        handle.set(volumes(50, 50, 100));
        assert_eq!(recording.log().bgm_levels.len(), 2);
    }

    #[test]
    fn a_fade_is_forwarded_under_the_new_volume() {
        let (audio, handle, recording) = setup(volumes(50, 100, 100));
        audio.play_bgm(&track(1.0));
        audio.set_bgm_level(0.0);
        audio.set_bgm_level(1.0);
        handle.set(volumes(100, 100, 100));
        audio.set_bgm_level(0.5);
        // The track was baked at 0.5, so full volume is a level of 2 and half of it is 1.
        assert_eq!(recording.log().bgm_levels, vec![0.0, 1.0, 2.0, 1.0]);
        assert!((recording.log().bgm.unwrap().volume - 0.5).abs() < 1e-6);
    }

    #[test]
    fn music_started_muted_stays_silent_and_can_be_raised() {
        let (audio, handle, recording) = setup(volumes(0, 100, 100));
        audio.play_bgm(&track(1.0));
        let log = recording.log();
        assert_eq!(log.bgm_levels, vec![0.0]);
        assert!((log.bgm.unwrap().volume - FLOOR).abs() < 1e-6);
        handle.set(volumes(50, 100, 100));
        let raised = *recording.log().bgm_levels.last().unwrap();
        assert!((raised * FLOOR - 0.5).abs() < 1e-6, "{raised}");
    }

    #[test]
    fn stopped_music_is_left_alone_by_later_changes() {
        let (audio, handle, recording) = setup(Volumes::FULL);
        audio.play_bgm(&track(1.0));
        audio.play_bgs(3, &track(1.0));
        audio.stop_bgm();
        audio.stop_bgs(3);
        handle.set(volumes(10, 10, 10));
        assert!(recording.log().bgm_levels.is_empty());
        assert!(recording.log().bgs_levels.is_empty());
    }

    #[test]
    fn stops_errors_and_voices_pass_through() {
        let (audio, _handle, recording) = setup(Volumes::FULL);
        audio.play_bgs(1, &track(1.0));
        audio.stop_sounds(Some(4));
        audio.stop_bgs(1);
        assert_eq!(recording.log().sound_stops, vec![Some(4)]);
        assert!(recording.log().bgs.is_empty());
        assert_eq!(audio.active_sounds(), 0);
        assert!(audio.take_errors().is_empty());
    }

    fn video(volume: f32) -> VideoAudio {
        VideoAudio {
            file: "Movie/a.ogv".to_owned(),
            clip: wolf_core::VideoAudioClip {
                sample_rate: 48_000,
                channels: 2,
                samples: vec![0.0; 4].into(),
            },
            looping: false,
            start_ms: 250,
            state: VideoAudioState {
                paused: false,
                speed: 1.5,
                volume,
            },
        }
    }

    #[test]
    fn a_videos_sound_plays_at_master_times_se_and_keeps_the_rest_of_its_state() {
        let (audio, _handle, recording) = setup(volumes(50, 100, 40));
        audio.play_video_audio(&video(0.5));
        audio.set_video_audio_state(
            "Movie/a.ogv",
            VideoAudioState {
                paused: true,
                speed: 2.0,
                volume: 1.0,
            },
        );
        audio.seek_video_audio("Movie/a.ogv", 900);
        audio.stop_video_audio("Movie/a.ogv");

        let log = recording.log();
        let [
            VideoAudioEvent::Play(played),
            VideoAudioEvent::State { state, .. },
            VideoAudioEvent::Seek { ms, .. },
            VideoAudioEvent::Stop { file },
        ] = log.video_audio.as_slice()
        else {
            panic!("events: {:?}", log.video_audio);
        };
        let scale = 0.5 * 0.4;
        assert_eq!(played.state.volume, 0.5 * scale);
        assert_eq!((played.start_ms, played.state.speed), (250, 1.5));
        assert!(!played.state.paused && !played.looping);
        assert_eq!(state.volume, scale);
        assert!(state.paused);
        assert_eq!((*ms, file.as_str()), (900, "Movie/a.ogv"));
    }
}
