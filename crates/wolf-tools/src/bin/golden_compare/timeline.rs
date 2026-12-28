//! The sound the game asked for, tick by tick, as `--audio-json` writes it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wolf_core::{AudioEngine, BgmTrack, RecordingAudio, SoundEffect, VideoAudio, VideoAudioState};

/// The most audio events `--audio-json` keeps, as the native capture.
pub(crate) const MAX_AUDIO_EVENTS: usize = 50_000;

/// One audio call, in the schema the native capture writes. `c` and `p` are the native run's
/// clocks and `num` its sound handle, which the engine has none of (`-1` on a stop, as there).
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct AudioEvent {
    pub(crate) c: Option<i64>,
    pub(crate) p: Option<u64>,
    pub(crate) tick: u64,
    pub(crate) kind: &'static str,
    pub(crate) num: Option<i32>,
    pub(crate) name: Option<String>,
    pub(crate) volume: Option<i32>,
    pub(crate) pitch: Option<i32>,
    pub(crate) pan: Option<i32>,
    pub(crate) fade_or_delay: Option<u32>,
    pub(crate) start: Option<i32>,
    pub(crate) channel: i32,
}

#[derive(Debug, Default)]
pub(crate) struct Timeline {
    pub(crate) events: Vec<AudioEvent>,
    pub(crate) dropped: u64,
}

/// The host's audio output for `--audio-json`: a [`RecordingAudio`] that also lists the plays
/// and stops in order. Clones share the list and the tick.
#[derive(Debug, Clone, Default)]
pub(crate) struct TimelineAudio {
    pub(crate) inner: RecordingAudio,
    pub(crate) timeline: Rc<RefCell<Timeline>>,
    /// The script tick the calls are stamped with.
    pub(crate) tick: Rc<Cell<u64>>,
}

/// A factor as the whole number it came from, `scale` being that number at 1.0.
#[allow(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "the factors are clamped to a few units, so the product is small; a NaN becomes 0"
)]
pub(crate) fn rounded(factor: f32, scale: f32) -> i32 {
    (factor * scale).round() as i32
}

impl TimelineAudio {
    pub(crate) fn push(&self, event: AudioEvent) {
        let mut timeline = self.timeline.borrow_mut();
        if timeline.events.len() < MAX_AUDIO_EVENTS {
            timeline.events.push(event);
        } else {
            timeline.dropped = timeline.dropped.saturating_add(1);
        }
    }

    /// A play of `name`; `volume` is a gain on `DxLib`'s square-root curve.
    pub(crate) fn played(
        &self,
        kind: &'static str,
        name: &str,
        (volume, pitch, pan): (f32, f32, f32),
        fade_or_delay: Option<u32>,
        start: Option<i32>,
        channel: i32,
    ) {
        self.push(AudioEvent {
            c: None,
            p: None,
            tick: self.tick.get(),
            kind,
            num: None,
            name: Some(name.to_owned()),
            volume: Some(rounded(volume * volume, 100.0)),
            pitch: Some(rounded(pitch, 100.0)),
            pan: Some(rounded(pan, 255.0)),
            fade_or_delay,
            start,
            channel,
        });
    }

    pub(crate) fn stopped(&self, kind: &'static str, channel: i32) {
        self.push(AudioEvent {
            c: None,
            p: None,
            tick: self.tick.get(),
            kind,
            num: Some(-1),
            name: None,
            volume: None,
            pitch: None,
            pan: None,
            fade_or_delay: None,
            start: None,
            channel,
        });
    }

    /// The `--audio-json` file. The zero addresses and the era `none` stand for what only a
    /// native executable has.
    pub(crate) fn to_json(&self) -> String {
        #[derive(serde::Serialize)]
        struct File<'a> {
            schema_version: u32,
            source: &'a str,
            exe_sha256_12: &'a str,
            sound_play_va: &'a str,
            sound_register_va: &'a str,
            sound_obj_va: &'a str,
            audio_era: &'a str,
            dropped: u64,
            events: &'a [AudioEvent],
        }
        let timeline = self.timeline.borrow();
        let file = File {
            schema_version: 1,
            source: "easywolf",
            exe_sha256_12: "",
            sound_play_va: "0x0",
            sound_register_va: "0x0",
            sound_obj_va: "0x0",
            audio_era: "none",
            dropped: timeline.dropped,
            events: &timeline.events,
        };
        // Only strings and numbers: serialisation cannot fail.
        serde_json::to_string_pretty(&file).unwrap_or_default() + "\n"
    }
}

impl AudioEngine for TimelineAudio {
    fn play_sound(&self, sound: &SoundEffect) {
        self.played(
            "se_play",
            &sound.file,
            (sound.volume, sound.pitch, sound.pan),
            Some(sound.delay),
            None,
            sound.channel,
        );
        self.inner.play_sound(sound);
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        self.played(
            "bgm_play",
            &bgm.file,
            (bgm.volume, bgm.pitch, bgm.pan),
            None,
            Some(bgm.start),
            0,
        );
        self.inner.play_bgm(bgm);
    }

    fn stop_bgm(&self) {
        self.stopped("bgm_stop", 0);
        self.inner.stop_bgm();
    }

    fn set_bgm_level(&self, level: f32) {
        self.inner.set_bgm_level(level);
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        self.played(
            "bgs_play",
            &bgs.file,
            (bgs.volume, bgs.pitch, bgs.pan),
            None,
            Some(bgs.start),
            channel,
        );
        self.inner.play_bgs(channel, bgs);
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        self.inner.set_bgs_level(channel, level);
    }

    fn stop_bgs(&self, channel: i32) {
        self.stopped("bgs_stop", channel);
        self.inner.stop_bgs(channel);
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        self.stopped("se_stop", channel.unwrap_or(-1));
        self.inner.stop_sounds(channel);
    }

    fn play_video_audio(&self, video: &VideoAudio) {
        self.inner.play_video_audio(video);
    }

    fn set_video_audio_state(&self, file: &str, state: VideoAudioState) {
        self.inner.set_video_audio_state(file, state);
    }

    fn seek_video_audio(&self, file: &str, ms: u32) {
        self.inner.seek_video_audio(file, ms);
    }

    fn stop_video_audio(&self, file: &str) {
        self.inner.stop_video_audio(file);
    }
}
