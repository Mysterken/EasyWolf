//! A long sound effect decoded as it plays sounds as the same file decoded beforehand.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use pretty_assertions::assert_eq;
use rodio::queue::SourcesQueueOutput;
use rodio::source::UniformSourceIterator;
use rodio::{ChannelCount, SampleRate};
use wolf_core::AudioMixer;

use super::*;

/// The frames of the test's file: longer than the beginning kept of a long effect.
const FRAMES: u32 = 40_000;

/// One file, a stereo ramp that never repeats, and a count of the times it is read.
struct Files {
    wav: Vec<u8>,
    reads: Rc<Cell<usize>>,
}

impl SoundFiles for Files {
    fn candidates(&self, relative: &str, _: &str) -> Vec<String> {
        vec![relative.to_owned()]
    }

    fn read(&self, _: &str) -> Result<Vec<u8>, String> {
        self.reads.set(self.reads.get() + 1);
        Ok(self.wav.clone())
    }
}

fn wav() -> Vec<u8> {
    let (rate, frames) = (44_100_u32, FRAMES);
    let data = frames * 4;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend([1, 0, 2, 0]);
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 4).to_le_bytes());
    bytes.extend([4, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(data.to_le_bytes());
    for n in 0..frames {
        let left = i16::try_from(n % 30_000).unwrap();
        bytes.extend(left.to_le_bytes());
        bytes.extend((left / 2).to_le_bytes());
    }
    bytes
}

/// A library that decodes as it plays every effect over `stream_over` bytes.
fn library(stream_over: Option<usize>) -> (SoundLibrary<Files>, Rc<Cell<usize>>) {
    let reads = Rc::new(Cell::new(0));
    let mut library = SoundLibrary::new(Files {
        wav: wav(),
        reads: Rc::clone(&reads),
    });
    library.set_stream_over(stream_over);
    (library, reads)
}

/// An output whose effects are pulled by the test, one queue per effect.
#[derive(Default)]
struct Pulled(RefCell<Vec<SourcesQueueOutput>>);

impl SoundOutput for Pulled {
    type Effect = Player;

    fn player<S: Source + Send + 'static>(&self, source: S) -> Player {
        self.effect(source)
    }

    fn effect<S: Source + Send + 'static>(&self, source: S) -> Player {
        let (player, queue) = Player::new();
        player.append(source);
        self.0.borrow_mut().push(queue);
        player
    }

    fn midi_rate(&self) -> Option<u32> {
        None
    }
}

impl Pulled {
    fn pull(&self, effect: usize, samples: usize) -> Vec<f32> {
        self.0.borrow_mut()[effect].by_ref().take(samples).collect()
    }
}

fn effect(volume: f32, pitch: f32, pan: f32, channel: i32) -> SoundEffect {
    SoundEffect {
        file: "SE/long.wav".to_owned(),
        volume,
        pitch,
        pan,
        channel,
        delay: 0,
    }
}

/// What the device's mixer makes of the effect: resampled to its own rate, to the end.
fn mixed(library: &SoundLibrary<Files>, sound: &SoundEffect) -> Vec<f32> {
    let (left, right) = pan_gains(sound.pan);
    let source = library.effect(&sound.file, "SE").unwrap();
    library.wait_for_effects();
    let source = source.amplify(sound.volume).speed(sound.pitch);
    UniformSourceIterator::new(
        ChannelVolume::new(source, vec![left, right]),
        ChannelCount::new(2).unwrap(),
        SampleRate::new(48_000).unwrap(),
    )
    .collect()
}

#[test]
fn a_streamed_effect_mixes_to_the_same_samples_at_any_volume_pitch_and_pan() {
    let (whole, _) = library(None);
    let (streamed, reads) = library(Some(0));
    for (volume, pitch, pan) in [(1.0, 1.0, 0.0), (0.4, 0.7, -0.5), (0.9, 1.5, 1.0)] {
        let sound = effect(volume, pitch, pan, 0);
        let expected = mixed(&whole, &sound);
        assert!(expected.iter().filter(|s| **s != 0.0).count() > 1_000);
        assert_eq!(mixed(&streamed, &sound), expected);
    }
    assert!(matches!(
        streamed.effect("SE/long.wav", "SE"),
        Some(wolf_host::native_audio::EffectSource::Streamed(_))
    ));
    assert_eq!(reads.get(), 1, "a replay reads nothing");
}

#[test]
fn a_short_effect_is_still_decoded_beforehand() {
    let (library, _) = library(Some(1 << 20));
    assert!(matches!(
        library.effect("SE/long.wav", "SE"),
        Some(wolf_host::native_audio::EffectSource::Decoded(_))
    ));
}

#[test]
fn two_of_one_streamed_effect_play_at_once_and_stop_as_decoded_ones_do() {
    let play = |stream_over| {
        let (library, _) = library(stream_over);
        let output = Pulled::default();
        let voices = Voices::<Player>::default();
        // Channel 1 plays a copy each, which overlaps.
        voices.play_sound(&library, &output, &effect(1.0, 1.0, 0.0, 1));
        library.wait_for_effects();
        let early = output.pull(0, 3_000);
        voices.play_sound(&library, &output, &effect(0.5, 1.2, 0.0, 1));
        library.wait_for_effects();
        let both = (output.pull(0, 3_000), output.pull(1, 3_000));
        assert_eq!(voices.active_sounds(), 2);
        voices.stop_sounds(Some(1));
        let stopped = (output.pull(0, 3_000), output.pull(1, 3_000));
        assert_eq!(voices.active_sounds(), 0);
        (early, both, stopped)
    };
    assert_eq!(play(Some(0)), play(None));
}

#[test]
fn a_delayed_streamed_effect_starts_at_its_frame_and_a_restored_state_ends_it() {
    struct Engine {
        library: SoundLibrary<Files>,
        output: Pulled,
        voices: Voices<Player>,
    }
    impl wolf_core::AudioEngine for Engine {
        fn play_sound(&self, sound: &SoundEffect) {
            self.voices.play_sound(&self.library, &self.output, sound);
        }
        fn play_bgm(&self, _: &BgmTrack) {}
        fn stop_bgm(&self) {}
        fn stop_sounds(&self, channel: Option<i32>) {
            self.voices.stop_sounds(channel);
        }
    }

    let engine = Engine {
        library: library(Some(0)).0,
        output: Pulled::default(),
        voices: Voices::default(),
    };
    let mut state = AudioMixer::new();
    state.play_sound(SoundEffect {
        delay: 3,
        ..effect(1.0, 1.0, 0.0, 0)
    });
    for _ in 0..3 {
        state.tick(&engine);
        assert_eq!(engine.voices.active_sounds(), 0);
    }
    state.tick(&engine);
    assert_eq!(engine.voices.active_sounds(), 1);
    engine.library.wait_for_effects();
    // The ramp's first frame is silent in both channels, the next is not.
    let heard = engine.output.pull(0, 400);
    assert!(heard.iter().any(|sample| *sample != 0.0));
    // A savestate holds no effect on its way: restoring one ends those that play.
    state.restore_playback(&engine, &AudioMixer::new());
    assert_eq!(engine.voices.active_sounds(), 0);
}

/// An output that plays its effects through a mixer, as the device does, and counts the
/// sources the mixer still holds.
struct Device {
    mixer: rodio::mixer::Mixer,
    live: Arc<()>,
}

impl SoundOutput for Device {
    type Effect = Player;

    fn player<S: Source + Send + 'static>(&self, source: S) -> Player {
        self.effect(source)
    }

    fn effect<S: Source + Send + 'static>(&self, source: S) -> Player {
        let player = Player::connect_new(&self.mixer);
        let live = Arc::clone(&self.live);
        // The closure, and its clone of `live`, go when the source does.
        player.append(
            source
                .amplify(1.0)
                .periodic_access(Duration::from_secs(1), move |_| {
                    let _held = &live;
                }),
        );
        player
    }

    fn midi_rate(&self) -> Option<u32> {
        None
    }
}

#[test]
fn going_back_to_a_saved_moment_lets_go_of_a_playing_streamed_effect() {
    let (library, _) = library(Some(0));
    let (mixer, mut played) = rodio::mixer::mixer(
        ChannelCount::new(2).unwrap(),
        SampleRate::new(44_100).unwrap(),
    );
    // As a device, the mixer plays silence when nothing else plays.
    mixer.add(rodio::source::Zero::new(
        ChannelCount::new(2).unwrap(),
        SampleRate::new(44_100).unwrap(),
    ));
    let device = Device {
        mixer,
        live: Arc::new(()),
    };
    let voices = Voices::<Player>::default();
    for _ in 0..20 {
        // Two copies at once, part heard, as when the player goes back during them.
        voices.play_sound(&library, &device, &effect(1.0, 1.0, 0.0, 1));
        library.wait_for_effects();
        voices.play_sound(&library, &device, &effect(1.0, 1.0, 0.0, 1));
        library.wait_for_effects();
        assert!(played.by_ref().take(2_000).any(|sample| sample != 0.0));
        assert_eq!(Arc::strong_count(&device.live), 3);
        // What a restore asks of the sound effects (`AudioMixer::restore_playback`).
        voices.stop_sounds(None);
        played.by_ref().take(2_000).for_each(drop);
        assert_eq!(voices.active_sounds(), 0);
        assert_eq!(Arc::strong_count(&device.live), 1);
    }
}

/// The decoded size of the test's file: 20 000 stereo frames of `f32`.
const DECODED: usize = FRAMES as usize * 2 * 4;

#[test]
fn a_budget_drops_the_effect_asked_for_longest_ago() {
    let (mut library, reads) = library(None);
    library.set_budget(Some(2 * DECODED));
    for file in ["a", "b", "a", "c"] {
        library.effect(file, "SE").unwrap();
    }
    assert_eq!((library.cached_sounds(), reads.get()), (2, 3));
    library.effect("a", "SE").unwrap();
    assert_eq!(reads.get(), 3, "asked for after b, so kept");
    library.effect("b", "SE").unwrap();
    assert_eq!(reads.get(), 4, "b went");
}

#[test]
fn a_playing_effect_stays_over_the_budget() {
    for stream_over in [None, Some(0)] {
        let (mut library, reads) = library(stream_over);
        library.set_budget(Some(0));
        let playing = library.effect("a", "SE").unwrap();
        // Waited for: the opener holds a file until it has opened it.
        library.effect("b", "SE").unwrap();
        library.wait_for_effects();
        library.effect("c", "SE").unwrap();
        library.wait_for_effects();
        // The one playing and the one asked for last.
        assert_eq!((library.cached_sounds(), reads.get()), (2, 3));
        library.effect("a", "SE").unwrap();
        assert_eq!(reads.get(), 3);
        drop(playing);
        library.wait_for_effects();
        library.effect("d", "SE").unwrap();
        assert_eq!(library.cached_sounds(), 1);
    }
}
