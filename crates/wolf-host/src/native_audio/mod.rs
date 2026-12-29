//! What the native front ends' `rodio` audio engines share: the sound sources and their cache
//! limits (`sources`), the MIDI synthesizer and its SoundFont loader (`midi`), and the
//! library that finds, decodes and caches a game's sounds (`library`). What is playing is
//! `wolf-native`'s sound player; the output device and its recovery are each front end's.

mod effects;
mod library;
mod midi;
pub mod output;
mod sources;
mod ui_voice;
mod video_voice;

pub use effects::{EffectSource, StreamedSource};
pub use library::{NO_SOUNDFONT, SoundFiles, SoundLibrary};
#[cfg(any(test, feature = "test-support"))]
pub use midi::test_support;
pub use midi::{
    MIDI_CHANNELS, MIDI_SAMPLE_RATE, MidiSource, Notice, SOUNDFONT_ENV, SoundFontCandidate,
    SoundFontInput, SoundFontLoader, SoundFontSlot, load_soundfont,
};
pub use sources::{
    BGM_CACHE_LIMIT, BgmSource, DecodedSound, PcmSource, SOUND_CACHE_LIMIT, SoundBytes, TaggedLoop,
    channel_count, is_midi, pan_gains, sample_rate,
};
pub use ui_voice::UiVoice;
pub use video_voice::{ClipSource, VideoVoices};
